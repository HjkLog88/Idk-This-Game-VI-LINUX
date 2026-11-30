#!/usr/bin/env bash
# Builds victory.exe on Linux for x86_64-pc-windows-msvc with cargo-xwin, which fetches Microsoft's CRT and
# Windows SDK (their licence is accepted by whoever uses it), and with --install copies it beside the title as
# victory-linux.exe (and its PDB), where scripts/linux/play.sh starts it.
#
#   scripts/linux/build.sh                       release build
#   scripts/linux/build.sh diag                  diagnostics build (timelines, captures, the F3 panel's recording time)
#   scripts/linux/build.sh linuxprof             release code with frame pointers, for perf (its own target folder)
#   scripts/linux/build.sh release --install [GAME_DIR]    and copy it beside the title (default ~/mnt/Game)
#   scripts/linux/build.sh release -- --features X         more arguments for cargo
#
# Needs rustup (the toolchain is pinned in rust-toolchain.toml) and cargo-xwin (`cargo install cargo-xwin
# --locked`); clang and lld for the C parts and the link.
set -euo pipefail
repo="$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
target=x86_64-pc-windows-msvc

build=release
install=""
game="${VICTORY_LINUX_GAME:-$HOME/mnt/Game}"
more=()
while (($#)); do
    case "$1" in
        release | diag | linuxprof) build="$1" ;;
        --install)
            install=1
            if [[ $# -gt 1 && "$2" != -* ]]; then game="$2"; shift; fi
            ;;
        --) shift; more=("$@"); break ;;
        -h | --help) sed -n '2,13p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

for tool in cargo rustup cargo-xwin clang lld-link; do
    command -v "$tool" >/dev/null || { echo "missing: $tool (see docs/linux.md)" >&2; exit 1; }
done

cd "$repo"
case "$build" in
    release) args=(--release) out="target/$target/release" ;;
    diag) args=(--profile diag --features diagnostics) out="target/$target/diag" ;;
    linuxprof)
        # Frame pointers let perf walk the stacks of our code under Wine; kept in a folder of their own so the
        # plain release build is not rebuilt each time.
        export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="${CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS:-} -C force-frame-pointers=yes"
        export CARGO_TARGET_DIR="$repo/target/linuxprof"
        args=(--release) out="target/linuxprof/$target/release"
        ;;
esac
cargo xwin build --locked -p victory --target "$target" "${args[@]}" "${more[@]}"
echo "built: $repo/$out/victory.exe"

if [[ -n "$install" ]]; then
    [[ -f "$game/game_scarlett_master.exe" ]] || { echo "no game_scarlett_master.exe in $game" >&2; exit 1; }
    name=victory-linux
    [[ "$build" != release ]] && name="victory-linux-$build"
    # Beside it, then over it: a game still running keeps the file it started from (written in place,
    # its mapped image would change under it).
    for ext in exe pdb; do
        cp -f "$out/victory.$ext" "$game/.$name.$ext.new" && mv -f "$game/.$name.$ext.new" "$game/$name.$ext"
    done
    echo "installed: $game/$name.exe"
fi
