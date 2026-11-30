# VIctory на Linux: сборка, запуск, замеры

Слой собирается на Linux как Windows-программа (`x86_64-pc-windows-msvc`, как у upstream) и работает под Wine
из GE-Proton 11-14. Зачем так, и что дальше: [PLAN.md](../PLAN.md).

## Что нужно

- `rustup` (toolchain закреплён в `rust-toolchain.toml`, rustup ставит его сам), `cargo-xwin`
  (`cargo install cargo-xwin --locked`), `clang` и `lld`. cargo-xwin скачивает MSVC CRT и Windows SDK; используя
  его, вы принимаете лицензию Microsoft на них.
- GE-Proton11-14 в `~/.local/share/Steam/compatibilitytools.d/` и префикс, в котором игра уже запускалась
  (`~/.local/share/victory-proton/pfx`: в нём vkd3d-proton, кеши, сейвы и логи).
- Дамп игры (по умолчанию `~/mnt/Game`) с `d3dcompiler_47.dll` рядом с `game_scarlett_master.exe`.
- Для профилирования: `perf` (`sudo pacman -S perf`).

Rustup можно поставить в домашний каталог, не трогая пакет Arch `rust`: скрипты ставят `~/.cargo/bin` первым
в `PATH`.

## Сборка и запуск

```sh
scripts/linux/build.sh release --install    # → ~/mnt/Game/victory-linux.exe (+ .pdb)
scripts/linux/play.sh                       # victory play под Wine; F1 меню, F3 панель
scripts/linux/play.sh -- --dlss off --fps 30 --set VICTORY_X=1   # аргументы victory play
scripts/linux/test.sh -p victory-shader     # тесты под Wine
```

DLSS и генерация кадров: файлы NVIDIA (Streamline, ~70 МБ, лицензии NVIDIA) ставит
`python3 -I scripts/linux/get-dlss.py` в `%LOCALAPPDATA%\victory\nvidia-sdk` префикса. `play.sh` делает это сам,
если DLSS выбран в F1 (или спрашивает один раз при `--dlss` не `off`): под Wine слой их скачать не может.
Режим меняется в F1, сохраняется сразу и применяется при следующем запуске.

Управление с клавиатуры и мыши, как в играх на ПК (WASD, мышь — камера, Shift — бег, G — клавиши
вождения): [controls.md](controls.md). Мышь включена по умолчанию (F1 → MOUSE LOOK).

`build.sh diag --install` даёт `victory-linux-diag.exe` (`play.sh --build diag`), `build.sh linuxprof` — release
с frame pointers для `perf`. Пути: `VICTORY_LINUX_GAME`, `VICTORY_PREFIX`, `VICTORY_PROTON`.

Wine: если рядом с репозиторием собран `../VI-WINE/proton` (GE-Proton11-14 со своим `ntdll.so`, меньше держит
блокировку памяти Wine вокруг отображений: ролик ~9 → 13-16 fps), `play.sh` и `test.sh` берут его, иначе GE-Proton11-14. Как собрать —
`linux/wine/README.md`.

Что `play.sh` выставляет со стороны Wine: `WINEDEBUG=-all`, ntsync (Wine этой сборки берёт `/dev/ntsync` сам),
vkd3d-proton из префикса, `VKD3D_CONFIG=dxr` (конфигурация, с которой игра запускалась), общий кеш шейдеров
NVIDIA на 20 ГБ. Без `gamemoderun` (только с `--gamemode`): GameMode 1.8 без `gamemode.ini` держит игру на быстрых
ядрах (0-11 из 16 у i5-14400F) и рывков в ролике при смене плана вдвое больше. Ключи для замеров: `--thin-threads`,
`--cpus`, `--vkd3d`, `--vkd3d-debug`, `--sync`, `--wayland`, `--mangohud`, `--gamemode`, `--dry-run` (`play.sh --help`).
Звук: `PULSE_LATENCY_MSEC=60` (буфер PulseAudio у Wine; меньший рвался при занятом процессоре).

Запись: `play.sh --record` (`--record-audio game|all|none`): слой (`VICTORY_RECORD`, `crates/victory-gpu/src/recorder.rs`)
шлёт кадры, как их отрисовала игра, 30 в секунду по localhost в `scripts/linux/record.py`, тот кодирует их NVENC
вместе со звуком игры в `~/Videos/victory/*.mkv`. Подробнее — [README](../README.md#запись).

## Замеры

Логи слоя: `~/.local/share/victory-proton/pfx/drive_c/users/steamuser/AppData/Local/victory/logs`.
`scripts/linux/logstat.py` сводит их: медианы по секундам, в которые игра рисовала сцену (≥ 1000 draw за кадр).

```sh
python3 -I scripts/linux/logstat.py                 # самый новый лог
python3 -I scripts/linux/logstat.py --csv a.log b.log
```

| Метрика | Строка лога | Что значит |
|---|---|---|
| `fps`, `ms_frame` | строка кадра | итог |
| `thin_us_per_call` | `VICTORY_THIN` | стоимость перевода одного вызова списка (Windows: 3,5-6,4 мкс) |
| `title_wait_present_ms` | `VICTORY_ASYNC_SUBMIT` | сколько игра ждёт слой у present |
| `card_busy_pct` | `the card's clock` | насколько занята видеокарта |
| `submit_thread_ms`, `preparing_ms`, `copies_ms` | | поток отправки и копии памяти |
| `descriptor_sync_ms`, `descriptor_asking_ms` | `descriptor records` | зеркало дескрипторов и опросы памяти |
| `dropped_no_pipeline` | строка кадра | draw без готового пайплайна (компиляция в игре) |
| `emulated_per_s` | `console CPU instructions emulated` | исключения от AMD-инструкций |

Исходная точка (GE-Proton11-14, release VIctory-NVIDIA, 2026-11-28, 81 с сцены): 3,5 fps, 285 мс на кадр,
THIN 22,8 мкс/вызов, игра ждёт у present 230 мс, видеокарта занята 15 %, 185 эмулированных инструкций в секунду.

### Как сравнивать

Один сейв, одно место, 60-90 с после загрузки, один переключатель за раз. Каждый прогон — отдельный лог;
сравнение — `logstat.py --csv` по ним. Разница меньше 5 % — шум.

## Цена примитивов: `victory host-bench`

Без игры, за минуту: что стоят под этим Wine и vkd3d-proton примитивы, на которые опирается слой (память,
write watch, исключения, heap, ожидания, view и дескрипторы D3D12, запись списков, submit). Удобно сравнивать
версии Proton и переключатели (`VKD3D_CONFIG`, ntsync или fsync). Результаты и выводы:
[linux-findings.md](linux-findings.md).

```sh
cd ~/mnt/Game && WINEPREFIX=~/.local/share/victory-proton/pfx WINEDEBUG=-all \
  WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core,d3d9,nvapi64,nvofapi64,d3dcompiler_47=n" \
  ~/.local/share/Steam/compatibilitytools.d/GE-Proton11-14-x86_64/files/bin/wine ./victory-linux.exe host-bench
# --only virtual_query: только эти строки
```

## Таймлайн (diag-сборка)

Где уходит кадр, по потокам: свои участки слоя, ожидания и кто их будит, долгие вызовы ядра по адресному
пространству (`VirtualQuery`, `GetWriteWatch`, `VirtualProtect`), время карты.

```sh
scripts/linux/build.sh diag --install
scripts/linux/play.sh --build diag --timeline 120+180,3    # по 3 кадра на 120-й и 180-й секунде
```

Файлы ложатся в `~/victory-linux-traces`: `timeline-*.json` (Chrome trace, для Perfetto) и рядом `.txt` с цепочкой
работы и ожиданий каждого кадра. Время отсчитывается от создания устройства: к этому моменту нужно стоять в
сцене (тот же сейв и место, что и для `logstat.py`).

## Профиль процессора: `perf` и `perf-top.py`

`perf` пишет плоский профиль процесса игры (без `-g`), `perf-top.py` сводит его по функциям: Wine, vkd3d-proton,
драйвер — по их символам, код слоя — по PDB рядом с `victory-linux.exe` (`llvm-symbolizer`). Wine загружает exe
не на предпочитаемый адрес и копирует его код в анонимную память, поэтому база берётся из `/proc/<pid>/maps`,
пока процесс жив.

```sh
pid=$(pgrep -f 'victory-linux.exe run' | head -1)
perf record -F 499 -p $pid -o run.data -- sleep 20
python3 -I scripts/linux/perf-top.py run.data --pid $pid --threads
```
