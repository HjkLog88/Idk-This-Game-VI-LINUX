# VIctory-LINUX

Запуск Xbox-сборки GTA VI (Series X|S, v1.0.2.1, ваш собственный дамп) на Linux. Слой совместимости
[VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA) собирается как Windows-программа и работает
под Wine (GE-Proton 11-14), с быстрыми путями для Linux.

Игровых файлов в репозитории нет и не будет: нужен свой дамп.

## Что сейчас работает

- Пролог проходится, открытый мир играбелен: около 30 fps с генерацией кадров DLSS (RTX 40/50). Есть
  подтормаживания при подгрузке районов, текстуры иногда подгружаются поздно.
- Клавиатура и мышь вместо геймпада (WASD, мышь — камера), геймпад тоже работает.
- DLSS и генерация кадров NVIDIA.
- Запись игры со звуком с первого кадра (`--record`, ниже).

Проверено на RTX 5070 Ti, i5-14400F, 32 ГБ ОЗУ, Arch Linux, PipeWire.

## Что нужно

- Видеокарта NVIDIA (RTX 20 и новее; генерация кадров DLSS — RTX 40/50), свежий драйвер.
- **Память: 32 ГБ ОЗУ и своп не меньше 16 ГБ.** В открытом мире игра занимает до 31 ГБ. Без свопа на диске
  её убивает OOM killer (одного zram на 4 ГБ мало). Своп-файл на 32 ГБ:

  ```sh
  sudo fallocate -l 32G /home/swapfile && sudo chmod 600 /home/swapfile
  sudo mkswap /home/swapfile && sudo swapon --priority 10 /home/swapfile
  echo '/home/swapfile none swap defaults,pri=10 0 0' | sudo tee -a /etc/fstab
  ```
- GE-Proton11-14 в `~/.local/share/Steam/compatibilitytools.d/`, или собранный рядом `../VI-WINE/proton`
  ([linux/wine/README.md](linux/wine/README.md): свой `ntdll.so`, заметно быстрее в роликах).
- Для сборки: `rustup`, `cargo-xwin` (`cargo install cargo-xwin --locked`), `clang`, `lld`. cargo-xwin скачивает
  MSVC CRT и Windows SDK; используя его, вы принимаете лицензию Microsoft на них.
- Для записи: `ffmpeg` (с NVENC), `pactl` (PipeWire или PulseAudio), `python3`.
- Дамп игры, по умолчанию в `~/mnt/Game`, с `d3dcompiler_47.dll` рядом с `game_scarlett_master.exe`.

## Сборка и запуск

```sh
scripts/linux/build.sh release --install     # → ~/mnt/Game/victory-linux.exe
scripts/linux/play.sh                        # запуск
scripts/linux/play.sh --record               # запуск с записью
```

При первом запуске с DLSS `play.sh` один раз предложит скачать файлы NVIDIA (Streamline, около 70 МБ, под
лицензиями NVIDIA). Под Wine слой не может скачать их сам.

В игре:
- **F1** — меню: разрешение, DLSS, генерация кадров, профиль консоли, мышь. Изменения применяются со
  следующего запуска.
- **F3** — панель: fps, время кадра, память.

Пути можно поменять: `VICTORY_LINUX_GAME` (папка игры), `VICTORY_PREFIX` (префикс Wine), `VICTORY_PROTON`.
Все ключи: `scripts/linux/play.sh --help`.

## Управление

| Клавиша | Действие |
|---|---|
| W A S D | ходьба |
| мышь, или I J K L | камера |
| Shift | бег, ещё раз — ускорение |
| Space | прыжок |
| левая / правая кнопка мыши | выстрел / прицел |
| F | сесть в машину / выйти |
| G | клавиши вождения вкл/выкл: W — газ, S — тормоз, Space — ручник |
| R | перезарядка, назад в меню |
| Q, Tab | колесо оружия (LB) |
| E | укрытие (RB) |
| стрелки, T | крестовина, телефон |
| Esc / V | пауза / карта |

Полная таблица, кнопки геймпада и настройки мыши: [docs/controls.md](docs/controls.md).

Если W вдруг перестала ходить, значит, включены клавиши вождения: нажмите G. В самолёте вождение не включайте:
газ — левая кнопка мыши, взлёт — S.

## Запись

```sh
scripts/linux/play.sh --record                    # звук только игры
scripts/linux/play.sh --record-audio all          # звук всего рабочего стола
scripts/linux/play.sh --record-audio none         # без звука
```

Запись идёт с первого кадра до выхода из игры в `~/Videos/victory/victory-<дата>-<время>.mkv`. Это HEVC через
NVENC (или H.264, или x264 без NVENC) и звук AAC. Если разрешение меняется на ходу, начинается новый файл.

Как это устроено:
- Слой забирает каждый кадр так, как его отрисовала игра: до генерации кадров, без панели F3 и меню F1.
- Кадры уходят ровно 30 раз в секунду по localhost в `scripts/linux/record.py`; если нового кадра нет,
  повторяется последний. Поэтому видео идёт в реальном времени и не расходится со звуком.
- Кодирует видеокарта: процессор игры не нагружается.
- Звук игры идёт через отдельный выход PipeWire «VIctory-recording». Вы его по-прежнему слышите (около 40 мс
  задержки), а звуки других программ в запись не попадают.

Matroska дописывается по ходу, так что файл, оборванный падением игры, проигрывается до места обрыва. Час
записи 1440p занимает примерно 8–12 ГБ. Частота кадров записи — `-- --set VICTORY_RECORD_FPS=60`.

## Если что-то не так

**Логи**:
- лог слоя: `~/.local/share/victory-proton/pfx/drive_c/users/steamuser/AppData/Local/victory/logs/`, самый
  новый файл;
- падения: `.../AppData/Local/victory/data/7952987A/crashes.log`. Туда же попадают первые исключения запуска.

| Что | Почему и что делать |
|---|---|
| Всё зависло, игра закрылась сама | Скорее всего, OOM killer: `journalctl -k \| grep -i oom`. Добавьте своп-файл (выше) |
| Рваный звук | `play.sh` даёт Wine 60 мс буфера PulseAudio. Если мало, поставьте больше: `PULSE_LATENCY_MSEC=90 scripts/linux/play.sh`. Если в логе есть `XMA rings ... took every block ready`, отстаёт наш декодер звука: пришлите лог |
| Фриз на загрузке, затем выход | Если в `crashes.log` есть `the dispatch of an exception loops`, слой закрыл игру вместо вечного фриза. Пришлите этот файл |
| W не ходит | Включены клавиши вождения: нажмите G |
| `host GPU device removed ... 0x887A0005` на первом кадре | Профиль Series S (F1 → CONSOLE): его вывод в два слоя под Wine пока роняет видеокарту (2026-11-30). Верните SERIES X |
| Первый запуск новой сборки медленный | Собираются пайплайны и кэш шейдеров NVIDIA. Со второго раза быстрее |

## Документация

- [docs/linux.md](docs/linux.md) — сборка, ключи `play.sh`, замеры: `logstat.py`, таймлайн, `perf`.
- [docs/controls.md](docs/controls.md) — управление.
- [docs/linux-findings.md](docs/linux-findings.md) — замеры и что из них следует.
- [PLAN.md](PLAN.md) — план работ.
- [linux/wine/README.md](linux/wine/README.md) — своя сборка Wine (VI-WINE).
- [docs/architecture.md](docs/architecture.md) — как устроен слой.
- [docs/README-upstream.md](docs/README-upstream.md) — README проекта VIctory-NVIDIA (Windows).

## Благодарности и лицензии

Слой — работа проекта [VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA) и его предшественников
(история в [docs/README-upstream.md](docs/README-upstream.md)). Файлы NVIDIA (DLSS, Streamline) и AMD
(FidelityFX) принадлежат им, распространяются под их лицензиями и в репозиторий не входят.
