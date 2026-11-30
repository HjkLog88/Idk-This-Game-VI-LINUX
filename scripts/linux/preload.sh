#!/usr/bin/env bash
# Makes the title's shaders and pipelines ahead of a run, for play.sh's runs to find them in the NVIDIA cache.
# `victory play --preload` starts about ten `warm` processes at once, and under Wine each writes a cache file of
# its own (nvcache/GLCache/.../*.bin) that the title never reads. Here they go one at a time, into the one file.
#
#   scripts/linux/preload.sh               shaders, then the pipelines earlier runs drew with (a while)
#   scripts/linux/preload.sh --all         every pipeline the title ever made (88 thousand: hours)
#   scripts/linux/preload.sh --again       those made before too (the first run here does that by itself)
#   scripts/linux/preload.sh --build diag  for victory-linux-diag.exe
#   scripts/linux/preload.sh --dry-run     show what would run
#
# Stopped (Ctrl+C), the next run goes on from there. A new build or graphics driver needs it again.
# Paths as play.sh's: VICTORY_LINUX_GAME, VICTORY_PREFIX, VICTORY_PROTON.
set -euo pipefail

game="${VICTORY_LINUX_GAME:-$HOME/mnt/Game}"
prefix="${VICTORY_PREFIX:-$HOME/.local/share/victory-proton/pfx}"
proton_ge="$HOME/.local/share/Steam/compatibilitytools.d/GE-Proton11-14-x86_64"
proton_vi="$(cd "$(dirname "$(readlink -f "$0")")/../../.." && pwd)/VI-WINE/proton"
[[ -x "$proton_vi/files/bin/wine" ]] || proton_vi="$proton_ge"
proton="${VICTORY_PROTON:-$proton_vi}"
build=release
used=--used
again=""
dry=""
while (($#)); do
    case "$1" in
        --build) build="$2"; shift ;;
        --all) used="" ;;
        --again) again=--again ;;
        --dry-run) dry=1 ;;
        -h | --help) sed -n '2,13p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

exe="victory-linux.exe"
[[ "$build" != release ]] && exe="victory-linux-$build.exe"
wine="$proton/files/bin/wine"
[[ -x "$wine" ]] || { echo "no Wine at $wine (VICTORY_PROTON)" >&2; exit 1; }
[[ -f "$game/$exe" ]] || { echo "no $game/$exe: scripts/linux/build.sh $build --install" >&2; exit 1; }

data="$(dirname "$prefix")"
victory="$prefix/drive_c/users/steamuser/AppData/Local/victory"
# The parallel preloads before this script marked their pipelines made, in files the title does not read:
# the first run here makes them again.
mark="$victory/preloaded-one-at-a-time"
[[ -f "$mark" ]] || again=--again

# play.sh's environment, and the settings victory play gives a run under Wine (apps/victory/src/play.rs,
# `wine_settings`): the translations, and so the pipelines, depend on them.
env=(
    WINEPREFIX="$prefix"
    WINEDEBUG="${WINEDEBUG:--all}"
    WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core,d3d9,nvapi64,nvofapi64,d3dcompiler_47=n;steam.exe=b"
    PROTON_ENABLE_NVAPI=1 DXVK_ENABLE_NVAPI=1
    VKD3D_CONFIG=dxr
    __GL_SHADER_DISK_CACHE=1 __GL_SHADER_DISK_CACHE_PATH="$data/nvcache"
    __GL_SHADER_DISK_CACHE_SIZE=21474836480 __GL_SHADER_DISK_CACHE_SKIP_CLEANUP=1
    VICTORY_SINGLE_LATCH=1 VICTORY_PIPELINE_SLOW=0
    VICTORY_RAY_TESTS=0 VICTORY_SOFT_VIEWS=1 VICTORY_PORT_CONSTANTS=1 VICTORY_INPLACE=1
)
shaders=("$wine" "./$exe" shaders .)
warm=("$wine" "./$exe" warm --jobs 1 $used $again)

if [[ -n "$dry" ]]; then
    printf '%s\n' "cd $game" "${env[@]}" "${shaders[*]}" "${warm[*]}"
    exit 0
fi
if pgrep -f 'victory-linux[-a-z]*\.exe play' >/dev/null; then
    echo "the game is running: close it first (both would write the same NVIDIA cache file)" >&2
    exit 1
fi

mkdir -p "$data/nvcache"
cd "$game"
# Ctrl+C: the warm processes Wine started go too.
trap 'echo; echo "stopped: what is done is kept"; WINEPREFIX="$prefix" "$proton/files/bin/wineserver" -k; exit 130' INT
began=$SECONDS
echo "1/2 shaders (those translated before are skipped)"
env "${env[@]}" "${shaders[@]}"
echo "2/2 pipelines, one process at a time${used:+ (those earlier runs drew with; --all for every one)}"
env "${env[@]}" "${warm[@]}"
touch "$mark"
echo "preloaded in $(((SECONDS - began) / 60)) min"
