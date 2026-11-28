# VIctory-LINUX: план порта (на базе VIctory-NVIDIA / foxhound)

> **Статус (2026-11-28):** этап 0 идёт — сборка на Linux, `play.sh`, `logstat.py`, `host-bench` готовы
> ([docs/linux.md](docs/linux.md)). Первые замеры ([docs/linux-findings.md](docs/linux-findings.md)) сдвигают
> приоритеты этапа 2: guard-fault'ов почти нет, исключения и вызовы vkd3d-proton дешёвые, главный подозреваемый —
> `VirtualQuery` по большим участкам памяти (85 мкс под Wine). Следующий шаг — таймлайн diag-сборки в игре.

## Контекст

VIctory-NVIDIA — слой совместимости на Rust (около 200 тыс. строк). Он запускает Xbox Series билд
v1.0.2.1 (`game_scarlett_master.exe`) как Windows PE: loader → HLE консольных API → D3D12.X →
D3D12 хоста, плюс свой транслятор шейдеров RDNA2 → DXIL. Под GE-Proton 11-14 на этой машине игра
даёт около 3,5 fps, огромный input lag и графические баги. Игра запускалась только с заранее
скомпилированными шейдерами.

**Цель:** 30 fps без RT. Минимум, который тоже засчитываем: 20 fps без апскейлеров. Input lag
должен быть сопоставим с Windows, багов «только на Linux» быть не должно.

**Машина:** i5-14400F (6P/12T + 4E, `cpu_core` 0-11, `cpu_atom` 12-15), 31 GiB RAM и 4 GiB zram,
RTX 5070 Ti 16 GB (ReBAR 16 GB), NVIDIA 620.70.06, ядро 7.3.4-zen, Hyprland (Wayland),
GE-Proton11-14 (wine-11.0 Staging, vkd3d-proton v3.1-83-GE).

## Диагноз по вашим логам (`victory-nvidia-play-20261128-111500-248.log`)

| Факт из лога | Что значит |
|---|---|
| `3.6 fps, 274 ms/frame`, 3-6 тыс. draws | исходная точка |
| `the card about 15% busy`, `nothing of ours queued 233 ms` | **видеокарта простаивает**, упираемся не в GPU |
| `threads of the title waited 232.8 ms at presents` | игра стоит и ждёт, пока слой переведёт её команды |
| `VICTORY_THIN: 23835 list calls in 655.9 ms (all threads)` | **27 мкс на вызов**; на Windows 3,5-6,4 мкс (`list/thin.rs`, `docs/findings.md`). Это стена, в 4-8 раз медленнее |
| submit-поток всего 21-28 мс/кадр | не стена |
| `descriptor records … 15.58 ms; 10.07 ms asking` | опросы памяти ОС (write watch / VirtualQuery) дорогие |
| `console CPU instructions emulated=65536` за ~150 с | ~430 исключений/с от AMD-инструкций (INSERTQ не патчится, MWAITX/CLZERO патчатся). На Intel под Wine каждое исключение дорогое |
| `host view heap capped at 1000000 … count=1245184` | ~245 тыс. view читают null-слот. Так же и на NVIDIA под Windows, но это кандидат на баги |
| `dropped 66 without a host pipeline (152 being made)`, `no host pipeline library` | пайплайны компилируются прямо в игре и не кешируются слоем: отсюда фризы и выпавшие draw |
| `shader does not translate … no wave64 lowering` | один compute-шейдер выпадает (вероятно, так же на Windows) |

Проверено на системе:
- В Wine из GE-Proton11-14 **kernel write watches работают** (uffd + `PAGEMAP_SCAN`,
  `trace:virtual:kernel_writewatch_init Using kernel write watches.`). Значит, `GetWriteWatch` сам
  по себе не вызывает page fault'ов, но каждый вызов идёт под глобальным `virtual_mutex` Wine.
- Guard'ы на view физических страниц (`watch.rs`: `VirtualProtect` + VEH `on_write`), `VirtualQuery`,
  `VirtualProtect` и `ReadProcessMemory` под Wine заметно дороже, чем в Windows: сигнал → диспатч
  исключения Wine → VEH → `NtContinue`, а все вызовы сериализуются на одном локе.
- В Wine включается **syscall user dispatch**, поэтому сырые Linux-syscall'ы из PE-кода делать
  **нельзя**: нужна unixlib (`.so`), см. этап 2.
- `/dev/ntsync` есть (0666), wineserver его поддерживает (`ntsync: up and running`).
- `ulimit -e = 0`, поэтому `SetThreadPriority` слоя под Wine ничего не делает (приоритеты ставит
  wineserver через setpriority).
- Wine правильно видит гибридный CPU (`fast=12 of=16`).
- Памяти впритык: на Windows слою нужно 27-34 GiB commit, а у вас 31 GiB RAM и 4 GiB zram.

**Честная оценка.** Эталон «30 fps на Windows» снят на Ryzen 9800X3D, и слой там упирается в CPU.
i5-14400F заметно слабее в однопотоке и кеше, так что даже на Windows здесь ожидаю около 20-25 fps.
Отсюда два вывода:
- **20 fps** — реальная цель после устранения Wine-накладных расходов (этапы 1-3).
- **30 fps** потребует ещё и снижения CPU-стоимости самого слоя (этап 4). Это поможет и Windows.

Все цифры ожидаемого прироста ниже — гипотезы. Их подтверждает или отменяет профилирование на этапе 0.

## Архитектура (решение)

```
title PE (Xbox x64) ─► victory.exe (PE, собирается на Linux) ─► Wine (GE-Proton 11-14, ntsync)
                         ├─ HLE / loader (как есть)
                         ├─ victory-gpu (D3D12) ─► vkd3d-proton ─► Vulkan NVIDIA
                         └─ Linux-быстрые пути ─► victory_linux.dll (builtin) ⇄ victory_linux.so
                                                    (uffd-WP async, PAGEMAP_SCAN, process_vm_readv)
```

- **Wine остаётся «Win32-личностью».** Игра — Windows x64 PE примерно с 700 импортами хоста, SEH,
  C++ EH и TLS. Чисто нативный ELF-хост означал бы переписать Wine.
- **Меняем горячие пути:** слой узнаёт, что работает под Wine, и обходит медленные API Wine.
  Linux-only возможности (асинхронный uffd write-protect и `PAGEMAP_SCAN` по view секций,
  которых нет в Windows) получаем через свою unixlib. Прецеденты такого подхода: wine-nvml,
  LatencyFleX-wine.
- **Код Windows-пути не трогаем.** Всё новое стоит за переключателями `VICTORY_LINUX_*` и по
  умолчанию включено только под Wine.
- **Нативный Vulkan-бэкенд** (SPIR-V эмиттер в `victory-shader` и Vulkan в `victory-gpu`, 112 тыс.
  строк D3D12) **сейчас не делаем.** Возвращаемся к нему, только если этап 3 покажет, что стена —
  именно vkd3d-proton.

## Этап 0. Форк, сборка на Linux, измерения (2-4 дня)

1. `VIctory-LINUX` = `git clone` VIctory-NVIDIA с историей (GPL-3.0), ветка `linux`.
   Asset-policy сохраняем: `cargo xtask policy`, `.sh` уже разрешён.
2. Тулчейн:
   - заменить пакет Arch `rust` на `rustup`, toolchain 1.98.1 и target `x86_64-pc-windows-msvc`
     (как в `rust-toolchain.toml`);
   - поставить `cargo-xwin` (скачивает MSVC CRT/SDK, лицензию Microsoft принимаете вы); clang и
     lld-link уже есть;
   - сборка: `cargo xwin build --release --locked -p victory --target x86_64-pc-windows-msvc`;
   - тесты: `cargo xwin test` с runner = wine;
   - проверить `/EXPORT:D3D12SDKVersion` в `apps/victory/build.rs` под lld-link;
   - добавить профиль `linuxprof` (release + `-C force-frame-pointers=yes`).
3. `scripts/linux/play.sh` заменяет `play-proton.sh`/`play-wine.sh` из дампа:
   - запуск через wine из GE-Proton, `WINEDEBUG=-all`, `PROTON_LOG` выключен;
   - ntsync включён, с проверкой `ntsync: up and running`;
   - фиксированные `VKD3D_SHADER_CACHE_PATH` и `__GL_SHADER_DISK_CACHE_PATH`;
   - `gamemoderun`, логи в одном месте;
   - DLSS-окружение отдельно, этап 3.4.
4. Бенч-протокол `scripts/linux/bench.sh`:
   - одна копия сейва и три точки: первые комнаты, улица, первая лодка; по 60 с;
   - снимаем из лога слоя `fps, ms/frame`, строку THIN, `card's clock`, `waited at presents`;
   - плюс MangoHud CSV и `nvidia-smi dmon`;
   - результаты складываем в `docs/linux-findings.md`.
5. Профилирование:
   - `perf` (поставить, `perf_event_paranoid` ≤ 1 на время замеров): `perf record -g`
     на linuxprof-сборке;
   - скрипт `scripts/linux/perf-pe-symbolize.py`: адреса из PE-модулей переводит в
     `llvm-symbolizer` + PDB;
   - `perf trace -s` / `strace -c -f`: сколько в секунду `rt_sigreturn` (≈ исключений), `mprotect`,
     `ioctl(PAGEMAP_SCAN)`, `futex`;
   - off-CPU (`perf sched` / bpf offcputime): ожидание на `virtual_mutex` и heap-локах Wine;
   - diag-сборка (`--profile diag --features diagnostics`): таймлайны, `timeline/hooks.rs` хукает
     и тайминг Win32-API.
6. GPU отдельно от CPU: записать кадр (`VICTORY_RECORD`, `docs/replay.md`) и проиграть его под
   Linux. Так узнаем чистое время GPU под vkd3d-proton (цель ≤ 33 мс при 1440p без апскейла).

**Ворота этапа 0:** известны топ-20 функций в 650 мс THIN-времени и в submit-потоке,
число исключений и syscall'ов в секунду, GPU-время кадра на replay.

## Этап 1. Быстрые победы без кода (1-2 дня)

Каждый пункт меряем A/B по протоколу этапа 0, по одному переключателю.
- Логи и отладка: `WINEDEBUG=-all`, без `PROTON_LOG` (+seh логирует каждое исключение).
- Синхронизация: ntsync, а не fsync. Сейчас `play-wine.sh` ставит `WINEFSYNC=1`.
- Потоки:
  - `VICTORY_THIN_THREADS` 4/6/8 (по умолчанию 8, а P-ядер 6);
  - меньше pipeline-воркеров;
  - `taskset`/`WINE_CPU_TOPOLOGY`: с E-ядрами и без;
  - gamemode с governor `performance`;
  - `ulimit -e` / limits.conf `nice`, чтобы заработали приоритеты потоков.
- vkd3d-proton:
  - убрать `VKD3D_CONFIG=dxr` (RT не нужен);
  - `upload_hvv` против `no_upload_hvv`;
  - один прогон с `VKD3D_DEBUG=warn VKD3D_SHADER_DEBUG=warn`: ищем ошибки компиляции dxil-spirv,
    из-за которых пропадают draw.
- Память: swapfile на 16-32 GB или zram 16 GB, чтобы не словить OOM (слою нужно 27-34 GiB).
- Вывод: XWayland против `PROTON_ENABLE_WAYLAND=1`, без vsync или mailbox, frame latency 1.
  Отдельно попробовать gamescope.

**Ворота:** таблица эффектов в `docs/linux-findings.md`, удачные значения внесены в `play.sh`.

## Этап 2. Linux-быстрые пути в слое (2-4 недели, основная работа). Цель ≥ 20 fps

Порядок задаём профиль этапа 0. Ниже ожидаемый порядок по выгоде.

1. **Платформа.**
   - `crates/victory-core/src/wine.rs`: детект Wine через `wine_get_version` из ntdll.
   - Новые crate `crates/victory-linux` (PE-сторона) и `linux/victory-linux-unix` (cdylib под
     `x86_64-unknown-linux-gnu`, вне Windows-workspace).
   - Builtin-DLL `victory_linux.dll` с builtin-сигнатурой Wine получает handle через
     `NtQueryVirtualMemory(MemoryWineUnixFuncs)` и вызывает `__wine_unix_call`.
   - Ставится в копию Proton: `GE-Proton11-14-victory/files/lib/wine/x86_64-{windows,unix}`.
   - Если обёртки нет, слой без ошибок откатывается на нынешние пути.
2. **Отслеживание записей без fault'ов** (`crates/victory-gpu/src/watch.rs`,
   `crates/victory-hle/src/modules/xmem.rs`):
   - Под Wine резервируем GPU-память игры без `MEM_WRITE_WATCH`: один диапазон нельзя
     зарегистрировать в двух uffd.
   - Регистрируем свой uffd в режиме WP_ASYNC на резервациях и на каждом view секции (проверить,
     что секции Wine лежат на shmem/memfd: `/proc/<pid>/maps`).
   - «Что записано» спрашиваем через `PAGEMAP_SCAN` (`PAGE_IS_WRITTEN` + `PM_SCAN_WP_MATCHING`,
     чтение и сброс одной операцией) по всем view блока.
   - Машина состояний `cover`/`open`/`views_mapped`/`on_write` заменяется сканом: guard'ов и
     `VirtualProtect` больше нет.
   - Свои записи слоя идут через собственный view (уже есть `VICTORY_LAND_BESIDE=1`) или
     сопровождаются явным повторным WP.
   - Remap view (`title_memory_remapped`) означает перерегистрацию.
3. **Своя книга памяти вместо `VirtualQuery`.** xmem — HLE-владелец всех map/unmap памяти игры, и
   на нём держим индекс «что смаплено». Его используют:
   - `texture.rs` («asking what of a texture's memory is mapped»);
   - `descriptor/host.rs`, `land.rs`, `console_insn.rs`.

   Под Wine `NtQueryVirtualMemory` сканирует vprot до конца региона под глобальным локом.
4. **`safecopy.rs`:** запасной путь через ядро (`ReadProcessMemory`/`NtWriteVirtualMemory` — под
   Wine это round-trip к wineserver) заменить на `process_vm_readv/writev` к себе через unixlib.
   Он возвращает EFAULT, а не падает. Fault'ов в `rep movsb` почти не останется: guard'ов нет.
5. **AMD-инструкции** (`crates/victory-loader/src/console_insn.rs`): INSERTQ/EXTRQ (imm-форма,
   6 байт) патчить при первом fault'е прыжком на сгенерированную заглушку на SSE4.1. Механизм как
   у `clzero_stub`/`patch()`. Регистровую форму (4 байта) — через трамплин, если встретится.
   Цель: 0 исключений в секунду после прогрева.
6. **Аллокатор:** `#[global_allocator]` = mimalloc в `apps/victory`. Heap Wine (`HeapAlloc`) с
   локами на 20+ потоков против per-thread heap'ов. Меряем и на Windows.
7. **Потоки** (`crates/victory-gpu/src/cores.rs`, `list/thin.rs`):
   - число THIN- и land-потоков считать от числа физических P-ядер, а не держать константу 8;
   - тяжёлые потоки (submit, THIN) — по одному на физическое ядро, без HT-соседей;
   - фоновые (texture pass, pipeline-воркеры) — на E-ядра.
8. Повторить профиль. Если в THIN по-прежнему доминирует vkd3d-proton/драйвер, переходим к этапу 3.

**Ворота:** ≥ 20 fps в первых комнатах, 0 guard-исключений, THIN ≤ 8 мкс/вызов.

## Этап 3. D3D12 → vkd3d-proton (1-3 недели, параллельно с этапом 2 после профиля)

1. Собрать vkd3d-proton (GE-дерево v3.1-83) из исходников с отладочной информацией (нужен
   `mingw-w64-gcc`) и профилировать по вызовам:
   - `CreateShaderResourceView` (кеш VkImageView);
   - `CopyDescriptors`;
   - `SetGraphicsRoot*`;
   - барьеры;
   - `ExecuteIndirect`: 2962/кадр, сигнатуры простые, путь DGC не нужен.
2. Сначала чиним на стороне слоя:
   - кеш хост-view по (ресурс, desc): сейчас 10 648 «raw twins» и ~11,5 тыс. записей слотов
     за кадр;
   - меньше повторных view placed-текстур;
   - склеивать барьеры и flush'и.
3. Кеш пайплайнов: выяснить, почему `no host pipeline library`. vkd3d-proton поддерживает
   `ID3D12PipelineLibrary`, есть и `VKD3D_CONFIG=pipeline_library_app_cache`. Сделать
   `victory.exe warm` под Wine штатным шагом `play.sh` после обновления, чтобы в игре не
   оставалось компиляций (`dropped … without a host pipeline` = 0).
4. DLSS SR под Proton (это путь к 30 fps, если упрёмся в GPU):
   - dxvk-nvapi, `nvngx.dll`/`_nvngx.dll` из драйвера в system32 префикса (сейчас «на Series X
     нужен DLSS, которого эта карта или файлы не дают»);
   - Streamline поверх vkd3d-proton;
   - FSR3 FG как альтернатива.
5. Если нужно — патчи vkd3d-proton (lock-free lookup view, пакетная запись дескрипторов) в нашей
   копии Proton.

## Этап 4. Снижение CPU-стоимости самого слоя: путь от ~20 к 30 fps (2-4 недели)

Пункты из «What is next» в `docs/findings.md`, на этой машине:
- разделить работу одной submission на два потока;
- запрашивать следующую submission, пока текущая отправляется;
- копии мелких буферов на карте (`VICTORY_CARD_BUFFERS_MIN_KB`).

Linux-специфика:
- `PAGEMAP_SCAN` дешёвый, поэтому гранулярность 4 КиБ (`VICTORY_PAGE_PARTS`) даст меньше копий
  и хешей;
- THP (`madvise`) для больших буферов, которые не отслеживаем;
- меньше вызовов списков за счёт слияния (`VICTORY_INDIRECT_MERGE` и аналоги).

Каждое изменение меряем, без замера не принимаем.

## Отдельные треки

**Input lag.** Главная причина — 280 мс на кадр, она уходит вместе с fps. Дальше:
- ограничить глубину очереди submissions: сейчас в линии до 31;
- frames in flight / максимальная задержка swapchain = 1;
- present без FIFO;
- Reflex через dxvk-nvapi + `VK_NV_low_latency2`;
- сравнить Wayland-native и XWayland.

Добавить метрику «возраст ввода при present»: момент чтения в HLE `gameinput` → present кадра,
в лог раз в секунду.

**Графические баги.**
1. Вы присылаете список и скриншоты. Сверяем с известными проблемами Windows (нет RT, выключен
   heat-haze, отражения) и отделяем баги «только Linux».
2. Для каждого бага «только Linux»:
   - `VKD3D_DEBUG`/`VKD3D_SHADER_DEBUG=warn`;
   - RenderDoc (Vulkan) или replay слоя;
   - бисекция проходов через `VICTORY_LEAVE_OUT`.
3. Подозреваемые (проверить, не предполагать): wave/quad-операции и helper lanes в dxil-spirv,
   null-дескрипторы и robustness, форматы и depth-копии, кап кучи в 1 млн view, пропуски draw
   из-за некомпилированных пайплайнов.

## Риски

- uffd-WP на view секций Wine: проверить backing (shmem/memfd) на этапе 0. Если backing
  файловый, остаются guard'ы, но реже и с батчингом `VirtualProtect`.
- Механизм unixlib для внешней DLL зависит от версии Wine. Фиксируемся на GE-Proton11-14 и
  держим откат.
- Если основную часть времени на CPU съедает драйвер NVIDIA (а не Wine/vkd3d), потолок ниже,
  и 30 fps без апскейла недостижимы на этом CPU. Тогда цель — DLSS SR или профиль Series S.
- 32 GB RAM — нижняя граница. Без swap'а возможны OOM-kill.

## Проверка (сквозная)

- **Сборка:** `cargo xwin build/test` проходят, `cargo xtask policy` чистый, Windows-CI не сломан
  (новые пути только под Wine).
- **Регресс-бенч:** `scripts/linux/bench.sh` на трёх точках, медианы fps/ms, THIN мкс/вызов,
  исключений в секунду, GPU busy %. Результаты коммитятся в `docs/linux-findings.md` после
  каждого этапа.
- **Ворота:**
  - этап 1 — эффект измерен;
  - этап 2 — ≥ 20 fps, 0 guard-исключений, THIN ≤ 8 мкс;
  - этап 3 — 0 выпавших draw без пайплайна после warm, GPU-время replay ≤ 33 мс;
  - этап 4 — 30 fps в первых комнатах без RT.
- **Стабильность:** 30-минутная сессия без device lost и OOM, пиковый RSS в логе.
- **Unit-тесты:** для uffd/PAGEMAP_SCAN пути — на синтетической памяти (своя программа под
  Wine, как `tests/fixtures/hle-probe`), без файлов игры.

## Что нужно от вас

- Разрешение поставить `rustup`, `cargo-xwin` (лицензия MSVC CRT/SDK), `perf`,
  `mingw-w64-gcc`, и временно поменять `perf_event_paranoid`.
- Описание или скриншоты графических багов и места в игре.
- Одна копия сейва для бенча.
