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

`build.sh diag --install` даёт `victory-linux-diag.exe` (`play.sh --build diag`), `build.sh linuxprof` — release
с frame pointers для `perf`. Пути: `VICTORY_LINUX_GAME`, `VICTORY_PREFIX`, `VICTORY_PROTON`.

Что `play.sh` выставляет со стороны Wine: `WINEDEBUG=-all`, ntsync (Wine этой сборки берёт `/dev/ntsync` сам),
vkd3d-proton из префикса, `VKD3D_CONFIG=dxr` (конфигурация, с которой игра запускалась), общий кеш шейдеров
NVIDIA на 20 ГБ, `gamemoderun`. Ключи для замеров: `--thin-threads`, `--cpus`, `--vkd3d`, `--vkd3d-debug`,
`--sync`, `--wayland`, `--mangohud`, `--dry-run` (`play.sh --help`).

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
