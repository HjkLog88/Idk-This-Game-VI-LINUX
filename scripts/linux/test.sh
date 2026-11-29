#!/usr/bin/env bash
# Runs the workspace's tests on Linux: built for x86_64-pc-windows-msvc with cargo-xwin and run under
# GE-Proton's Wine, in the prefix the title runs in (tests that need a GPU get vkd3d-proton there).
#
#   scripts/linux/test.sh                        every crate
#   scripts/linux/test.sh -p victory-loader      one crate (any cargo test arguments)
#   scripts/linux/test.sh -p victory-shader -- name_filter
#
# Left out of the default run: victory-loader's loads_binds_and_calls_probe, which builds its fixture by running
# cargo from inside the test, and there is no Windows cargo under Wine.
#
# Paths as in scripts/linux/play.sh: VICTORY_PREFIX, VICTORY_PROTON.
set -euo pipefail
repo="$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
prefix="${VICTORY_PREFIX:-$HOME/.local/share/victory-proton/pfx}"
# VI-WINE (linux/wine/README.md) when it is built beside this repository: GE-Proton11-14 with an ntdll.so that
# holds Wine's memory lock less around mappings (cutscene ~9 to 13-16 fps, runs 42, 46-47; ten minutes without a
# fault, run 37).
proton_ge="$HOME/.local/share/Steam/compatibilitytools.d/GE-Proton11-14-x86_64"
proton_vi="$(cd "$(dirname "$(readlink -f "$0")")/../../.." && pwd)/VI-WINE/proton"
[[ -x "$proton_vi/files/bin/wine" ]] || proton_vi="$proton_ge"
proton="${VICTORY_PROTON:-$proton_vi}"

export WINEPREFIX="$prefix"
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core,d3d9,nvapi64,nvofapi64=n;steam.exe=b"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER="$proton/files/bin/wine"
# vkd3d-proton keeps its pipeline cache in the current folder (a crate's, for cargo test): outside the
# repository instead.
export VKD3D_SHADER_CACHE_PATH="${VKD3D_SHADER_CACHE_PATH:-$(dirname "$prefix")/vkd3d-test-cache}"
mkdir -p "$VKD3D_SHADER_CACHE_PATH"
cd "$repo"
args=("$@")
[[ ${#args[@]} -eq 0 ]] && args=(--workspace -- --skip loads_binds_and_calls_probe)
exec cargo xwin test --locked --target x86_64-pc-windows-msvc "${args[@]}"
