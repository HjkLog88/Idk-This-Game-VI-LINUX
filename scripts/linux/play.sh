#!/usr/bin/env bash
# Starts the title on Linux: victory-linux.exe (scripts/linux/build.sh --install) beside the title's
# game_scarlett_master.exe, under GE-Proton's Wine, as `victory play` (the layer's own settings, the F1 menu
# and the F3 panel). Arguments after -- go to `victory play` (--series-s, --res, --dlss off, --fps,
# --set VICTORY_X=1, --preload; `victory play --help` lists them).
#
#   scripts/linux/play.sh                          release build, the Wine side set as below
#   scripts/linux/play.sh --build diag             victory-linux-diag.exe
#   scripts/linux/play.sh --thin-threads 6         threads that translate list calls (the layer's default: 8)
#   scripts/linux/play.sh --cpus 0-11              only these CPUs (here 0-11 are the fast cores' threads)
#   scripts/linux/play.sh --vkd3d ''               VKD3D_CONFIG (default: dxr, the configuration that ran)
#   scripts/linux/play.sh --vkd3d-debug warn       vkd3d-proton's and its shader compiler's warnings on stderr
#   scripts/linux/play.sh --sync fsync             fsync instead of ntsync
#   scripts/linux/play.sh --wayland                Wine's Wayland driver instead of XWayland (no DISPLAY)
#   scripts/linux/play.sh --mangohud               MangoHud overlay
#   scripts/linux/play.sh --gamemode               under gamemoderun (1.8 holds the game to the fast cores)
#   scripts/linux/play.sh --build diag --timeline 90+150,3
#                                                  diagnostics timelines (VICTORY_TIMELINE): 3 frames at 90 s and
#                                                  at 150 s, into ~/victory-linux-traces (VICTORY_LINUX_TRACES)
#   scripts/linux/play.sh --record                 record the game from its first frame, with its sound, into
#                                                  ~/Videos/victory (scripts/linux/record.py; NVENC)
#   scripts/linux/play.sh --record-audio all       the whole desktop's sound in the recording (default: the game's)
#   scripts/linux/play.sh --dry-run                show what would run
#   scripts/linux/play.sh -- --dlss off --set VICTORY_LEAVE_OUT=
#
# Paths: VICTORY_LINUX_GAME (default ~/mnt/Game), VICTORY_PREFIX (default ~/.local/share/victory-proton/pfx,
# the prefix the earlier runs used: its caches, saves and logs are kept), VICTORY_PROTON (default ../VI-WINE/proton when built, else GE-Proton11-14).
set -euo pipefail
here="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"

game="${VICTORY_LINUX_GAME:-$HOME/mnt/Game}"
prefix="${VICTORY_PREFIX:-$HOME/.local/share/victory-proton/pfx}"
# VI-WINE (linux/wine/README.md) when it is built beside this repository: GE-Proton11-14 with an ntdll.so that
# holds Wine's memory lock less around mappings (cutscene ~9 to 13-16 fps, runs 42, 46-47; ten minutes without a
# fault, run 37).
proton_ge="$HOME/.local/share/Steam/compatibilitytools.d/GE-Proton11-14-x86_64"
proton_vi="$(cd "$(dirname "$(readlink -f "$0")")/../../.." && pwd)/VI-WINE/proton"
[[ -x "$proton_vi/files/bin/wine" ]] || proton_vi="$proton_ge"
proton="${VICTORY_PROTON:-$proton_vi}"
build=release
thin=""
cpus=""
vkd3d=dxr
vkd3d_debug=none
sync=ntsync
wayland=""
mangohud=""
timeline=""
# Not under gamemode unless asked: gamemode 1.8 with no gamemode.ini holds the whole game to the fast
# cores (pin_cores; CPUs 0-11 of an i5-14400F's 16), again every few seconds whatever the game's threads
# are set to, and the slow cores stand idle while a cutscene's change of shot has 16 DirectStorage
# workers unpacking at once beside the title's threads and ours. With every CPU, frames over 100 ms in
# the prologue at 15 rendered (30 shown with frame generation 2x): 26 and 32 per 100 s against 42-60 in
# nine runs under gamemode (runs 130-147). Its CPU governor made no difference (run 122).
gamemode=""
dry=""
record=""
record_audio=game
play=()
while (($#)); do
    case "$1" in
        --build) build="$2"; shift ;;
        --thin-threads) thin="$2"; shift ;;
        --cpus) cpus="$2"; shift ;;
        --vkd3d) vkd3d="$2"; shift ;;
        --vkd3d-debug) vkd3d_debug="$2"; shift ;;
        --sync) sync="$2"; shift ;;
        --wayland) wayland=1 ;;
        --mangohud) mangohud=1 ;;
        --timeline) timeline="$2"; shift ;;
        --gamemode) gamemode=1 ;;
        --no-gamemode) gamemode="" ;; # the default now
        --dry-run) dry=1 ;;
        --) shift; play=("$@"); break ;;
        --record) record=1 ;;
        --record-audio) record=1; record_audio="$2"; shift ;;
        -h | --help) sed -n '2,28p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1 (arguments for victory play go after --)" >&2; exit 2 ;;
    esac
    shift
done

exe="victory-linux.exe"
[[ "$build" != release ]] && exe="victory-linux-$build.exe"
wine="$proton/files/bin/wine"
[[ -x "$wine" ]] || { echo "no Wine at $wine (VICTORY_PROTON)" >&2; exit 1; }
[[ -f "$game/game_scarlett_master.exe" ]] || { echo "no game_scarlett_master.exe in $game (VICTORY_LINUX_GAME)" >&2; exit 1; }
[[ -f "$game/$exe" ]] || { echo "no $game/$exe: scripts/linux/build.sh $build --install" >&2; exit 1; }

data="$(dirname "$prefix")"
env=(
    WINEPREFIX="$prefix"
    WINEDEBUG="${WINEDEBUG:--all}"
    # vkd3d-proton and DXVK from the prefix (as Proton sets them up); d3dcompiler_47 is the one beside the
    # title (the layer compiles its own small HLSL programs with it).
    WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core,d3d9,nvapi64,nvofapi64,d3dcompiler_47=n;steam.exe=b"
    PROTON_ENABLE_NVAPI=1 DXVK_ENABLE_NVAPI=1
    # Wine's PulseAudio driver (PipeWire's pulse server here) with 60 ms of buffer, not its default: the
    # title's mixer, one thread among dozens busy at 30 fps, now and then wrote late, and the sound tore.
    PULSE_LATENCY_MSEC="${PULSE_LATENCY_MSEC:-60}"
    VKD3D_CONFIG="$vkd3d" VKD3D_DEBUG="$vkd3d_debug" VKD3D_SHADER_DEBUG="$vkd3d_debug"
    # One NVIDIA shader cache, big enough to keep every pipeline of the title.
    __GL_SHADER_DISK_CACHE=1 __GL_SHADER_DISK_CACHE_PATH="$data/nvcache"
    __GL_SHADER_DISK_CACHE_SIZE=21474836480 __GL_SHADER_DISK_CACHE_SKIP_CLEANUP=1
)
case "$sync" in
    ntsync) ;; # this Wine takes /dev/ntsync by itself ("ntsync: up and running.")
    fsync) env+=(PROTON_NO_NTSYNC=1 WINEFSYNC=1) ;;
    *) echo "--sync: ntsync or fsync" >&2; exit 2 ;;
esac
[[ -n "$mangohud" ]] && env+=(MANGOHUD=1)
# Pipelines the driver has not made before are slow under Wine (each concurrently running process of the
# preload kept its own NVIDIA cache file, the title reads one): the layer's limit of two slow ones at once
# left hundreds queued behind them and their draws dropped. Before any of the user's own --set.
# vkd3d-proton's DXIL to SPIR-V recursed without end on every loop with several back edges (the title's shadow
# tracers: no pipeline, dark interiors and hair): one latch per loop in the DXIL the layer emits.
play=(--set VICTORY_PIPELINE_SLOW=0 --set VICTORY_SINGLE_LATCH=1 "${play[@]}")
record_port=47520
[[ -n "$record" ]] && play+=(--set "VICTORY_RECORD=127.0.0.1:$record_port")
[[ -n "$thin" ]] && play+=(--set "VICTORY_THIN_THREADS=$thin")
if [[ -n "$timeline" ]]; then
    [[ "$build" == diag ]] || { echo "--timeline needs --build diag" >&2; exit 2; }
    traces="${VICTORY_LINUX_TRACES:-$HOME/victory-linux-traces}"
    mkdir -p "$traces"
    # Wine shows the Linux root as Z:.
    file="Z:$(printf '%s' "$traces/timeline-$(date +%Y%m%d-%H%M%S).json" | tr / '\\')"
    play+=(--set "VICTORY_TIMELINE=$timeline,$file")
fi

command=()
[[ -n "$wayland" ]] && command+=(env -u DISPLAY)
[[ -n "$gamemode" ]] && command -v gamemoderun >/dev/null && command+=(gamemoderun)
[[ -n "$cpus" ]] && command+=(taskset -c "$cpus")
command+=("$wine" "./$exe" play "${play[@]}")

if [[ -n "$dry" ]]; then
    printf '%s\n' "cd $game" "${env[@]}" "${command[*]}"
    exit 0
fi

# DLSS needs NVIDIA's files, which the layer fetches with PowerShell, a stub under Wine: they come from
# get-dlss.py here, as the layer would. Picked in the F1 menu, they are fetched without asking (the menu
# says so); else asked once (a "no" is kept in nvidia-sdk/declined, as the layer keeps it).
victory="$prefix/drive_c/users/steamuser/AppData/Local/victory"
sdk="$victory/nvidia-sdk"
if [[ ! -f "$sdk/Streamline/bin/x64/sl.interposer.dll" && -z "${VICTORY_STREAMLINE_DIR:-}" ]]; then
    picked=$(sed -n 's/^VICTORY_MENU_DLSS=\([a-z]*\).*/\1/p' "$victory/victory-settings.txt" 2>/dev/null | tail -1)
    dlss=quality # victory play's default
    for ((i = 0; i < ${#play[@]}; i++)); do
        [[ "${play[i]}" == --dlss ]] && dlss="${play[i + 1]:-}"
        [[ "${play[i]}" == --dlss=* ]] && dlss="${play[i]#--dlss=}"
    done
    if [[ -n "$picked" && "$picked" != off ]]; then
        echo "DLSS was picked in the F1 menu: fetching NVIDIA's files (theirs, under NVIDIA's licences; about 70 MB, once)."
        python3 -I "$(dirname "$0")/get-dlss.py" --to "$sdk" || echo "Not fetched: the game runs without DLSS this time."
    elif [[ -z "$picked" && "$dlss" != off && ! -f "$sdk/declined" && -t 0 ]]; then
        echo "NVIDIA's DLSS and frame generation files are not here yet: theirs, under NVIDIA's licences, from"
        read -r -p "github.com/NVIDIA-RTX/Streamline (about 70 MB, once). Download them now? [Y/n] " answer
        if [[ "${answer,,}" == n* ]]; then
            mkdir -p "$sdk" && printf 'asked once; scripts/linux/get-dlss.py fetches them\r\n' > "$sdk/declined"
        else
            python3 -I "$(dirname "$0")/get-dlss.py" --to "$sdk" || echo "Not fetched: the game runs without DLSS this time."
        fi
    fi
fi
mkdir -p "$data/nvcache"
cd "$game"
echo "logs: $prefix/drive_c/users/steamuser/AppData/Local/victory/logs (scripts/linux/logstat.py sums them up)"
if [[ -n "$record" ]]; then
    # The listener outlives this script's exec into Wine, and ends a little after the game.
    python3 -I "$here/record.py" --port "$record_port" --audio "$record_audio" &
    sleep 1
fi
exec env "${env[@]}" "${command[@]}"
