# VI-WINE: GE-Proton11-14 with VIctory's Wine changes

Only `ntdll.so` (the Unix side of ntdll) is rebuilt; everything else is GE-Proton11-14 as shipped.
The tree lives outside this repository, in `~/VIctory-NVIDIA/VI-WINE`.

## Patches

- `0001-ntdll-victory-virtual-mutex.patch`: less held under `virtual_mutex`, the lock every memory
  call of every thread goes through. In-run switch for each: `..._AB=<file>` (under the lock while the
  file is there).
  - **On:** a file mapping's and unmapping's request to wineserver goes without the lock; the view stays
    in the tree meanwhile and is looked for again after (`VICTORY_MAP_LOCKED=1`: as before;
    `VICTORY_MAP_AB`; images and system views as before). Cutscene ~9 to 13-16 fps.
  - **Off** (`VICTORY_FAULT_LOCKED=0` turns it on): a fault Wine would not take (no guard page; for a
    write, no write watch and no write access) goes to the exception handlers without the lock. Nothing
    gained on top of the above.
  - **Off** (`VICTORY_WW_LOCKED=0` turns it on): `NtGetWriteWatch` with the kernel's write watches
    scans without the lock (scans one at a time under a lock of their own). Textures came out wrong
    with it.
  - `victory_vmstat.h`: `VICTORY_VMSTAT=<file>` appends, every 5 s, per function: calls, ms waited
    for the lock, ms held, longest hold.
  - These are Unix environment variables: set them in the shell before `scripts/linux/play.sh`,
    not with `--set` (that sets the title's Windows environment, which ntdll.so does not read).

## Rebuilding

```sh
cd ~/VIctory-NVIDIA/VI-WINE
# GE-Proton11-14 (tag commit 777d72b4), its wine (ValveSoftware/wine a47c73f5) and wine-staging (6cc805ea)
git init ge && git -C ge fetch --depth 1 https://github.com/GloriousEggroll/proton-ge-custom 777d72b4ae50b3121ac46df2a7605bb2d6156840 && git -C ge checkout FETCH_HEAD
git init ge/wine && git -C ge/wine fetch --depth 1 https://github.com/ValveSoftware/wine a47c73f52fd7b2efafc1c560710f3a5099ae51e0 \
  && git -C ge/wine fetch --depth 2 https://github.com/ValveSoftware/wine e813ca5771658b00875924ab88d525322e50d39f \
  && git -C ge/wine checkout a47c73f52fd7b2efafc1c560710f3a5099ae51e0
git init ge/wine-staging && git -C ge/wine-staging fetch --depth 1 https://github.com/wine-staging/wine-staging 6cc805ea57132eeaf44764e9213823c9b8d0d300 && git -C ge/wine-staging checkout FETCH_HEAD
# GE's wine patches: lines 1-15 and 123-798 of its protonprep script
(cd ge && { sed -n 1,15p patches/protonprep-valve-staging.sh; sed -n 123,798p patches/protonprep-valve-staging.sh; } > ../wine-prep.sh && bash ../wine-prep.sh > ../wine-prep.log 2>&1)
(cd ge/wine && ./tools/make_specfiles && XDG_CACHE_HOME=$PWD/../../cache python3 dlls/winevulkan/make_vulkan \
  && patch -p1 < ~/VIctory-NVIDIA/VIctory-LINUX/linux/wine/0001-ntdll-victory-virtual-mutex.patch)
mkdir -p build64 && cd build64 && ../ge/wine/configure --enable-win64 --without-mingw --disable-tests CFLAGS="-O2 -g -Wno-discarded-qualifiers"
make -j16 dlls/ntdll/ntdll.so
# The Proton to run: a full copy (the shipped ntdll.so is a hard link; never replace it in place)
cp -a ~/.local/share/Steam/compatibilitytools.d/GE-Proton11-14-x86_64 ../proton
rm ../proton/files/lib/wine/x86_64-unix/ntdll.so && cp dlls/ntdll/ntdll.so ../proton/files/lib/wine/x86_64-unix/
```

Then `VICTORY_PROTON=~/VIctory-NVIDIA/VI-WINE/proton scripts/linux/play.sh` (and the same for
`scripts/linux/test.sh`). The rebuilt `ntdll.so` without the patch exports the same symbols as GE's and
passes the layer's `watch::`, `titlewrite::`, `xmem::` and `dstorage::` tests.
