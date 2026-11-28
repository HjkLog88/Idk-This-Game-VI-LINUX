"""Where the time of a run under Wine goes, by function, from a flat perf
profile: Wine's, vkd3d-proton's and the driver's code (ELF and PE files perf
can name) and the layer's own (`victory-linux.exe`, which Wine copies into
anonymous memory at its preferred base: named here from its PDB with
llvm-symbolizer).

    perf record -F 499 -p <pid> -o run.data -- sleep 20      # no -g needed
    python3 -I scripts/linux/perf-top.py run.data --pid <pid> [--threads] [--top 40]

Wine loads the exe where it likes (it is built relocatable), and its code is
copied to anonymous memory, which perf does not record: where it lies is read
from /proc/<pid>/maps while the process runs (`--pid`: its header page is
mapped from the file), or given (`--base 0x...`).

`--threads`: the same, for each thread name (Wine gives Linux the names the
layer gives its threads). Only the standard library, perf and llvm-symbolizer
are used.
"""

import argparse
import collections
import os
import re
import subprocess
import sys

def image(exe):
    """The exe's preferred base and its SizeOfImage."""
    import struct

    with open(exe, "rb") as f:
        head = f.read(4096)
    pe = struct.unpack_from("<I", head, 0x3C)[0]
    base = struct.unpack_from("<Q", head, pe + 24 + 24)[0]
    size = struct.unpack_from("<I", head, pe + 24 + 56)[0]
    return base, size


def loaded_at(pid, exe):
    """Where process `pid` has the exe: the address of the page mapped from the
    file's start (its headers)."""
    name = os.path.realpath(exe)
    with open(f"/proc/{pid}/maps") as f:
        for line in f:
            parts = line.split()
            if len(parts) >= 6 and parts[2] == "00000000" and os.path.realpath(parts[5]) == name:
                return int(parts[0].split("-")[0], 16)
    return None


def samples(data):
    """(thread name, ip, symbol, dso) of each sample."""
    out = subprocess.run(
        ["perf", "script", "-i", data, "-F", "comm,ip,sym,dso", "--no-demangle"],
        capture_output=True,
        text=True,
        errors="replace",
    ).stdout
    line_re = re.compile(r"^\s*(?P<comm>.*?)\s+(?P<ip>[0-9a-f]+)\s+(?P<sym>.*?)\s+\((?P<dso>[^)]*)\)\s*$")
    for line in out.splitlines():
        m = line_re.match(line)
        if m:
            yield m.group("comm"), int(m.group("ip"), 16), m.group("sym"), m.group("dso")


def symbolize(exe, addresses, shift):
    """Function names of addresses in the exe (loaded `shift` bytes from its
    preferred base), from its PDB."""
    if not addresses:
        return {}
    text = "\n".join(hex(a - shift) for a in addresses) + "\n"
    command = ["llvm-symbolizer", "--obj=" + exe, "--functions=linkage", "--no-inlines", "--demangle"]
    # The exe names its PDB without a folder: the one beside it (build.sh --install puts it there).
    pdb = os.path.splitext(exe)[0] + ".pdb"
    if os.path.exists(pdb):
        command.append("--pdb=" + pdb)
    out = subprocess.run(
        command,
        input=text,
        capture_output=True,
        text=True,
        errors="replace",
    ).stdout
    # Two lines per address (function, file:line), then a blank one.
    names = [b.split("\n")[0] for b in out.strip("\n").split("\n\n")]
    return dict(zip(addresses, names))


def short(name):
    """A function's name without its crate hash and generics noise."""
    name = re.sub(r"::h[0-9a-f]{16}$", "", name)
    name = re.sub(r"<[^<>]*>", "<>", name)
    return name[:110]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("data", help="perf.data of the run")
    parser.add_argument("--exe", default=os.path.expanduser("~/mnt/Game/victory-linux.exe"))
    parser.add_argument("--pid", type=int, help="the running process, to find where the exe is loaded")
    parser.add_argument("--base", type=lambda v: int(v, 16), help="where the exe is loaded (hex)")
    parser.add_argument("--top", type=int, default=40)
    parser.add_argument("--threads", action="store_true", help="a table for each thread name")
    args = parser.parse_args()

    preferred, size = image(args.exe)
    base = args.base or (loaded_at(args.pid, args.exe) if args.pid else None) or preferred
    end = base + size
    rows = list(samples(args.data))
    if not rows:
        sys.exit("no samples (perf script found none)")
    ours = sorted({ip for _, ip, sym, _ in rows if base <= ip < end and sym in ("[unknown]", "")})
    names = symbolize(args.exe, ours, base - preferred)

    def key(ip, sym, dso):
        if base <= ip < end and ip in names:
            return "victory: " + short(names[ip])
        if sym in ("[unknown]", ""):
            return f"{os.path.basename(dso) or '?'} +{ip & 0xFFF:#x}?"
        return f"{os.path.basename(dso)}: {short(sym)}"

    tables = collections.defaultdict(collections.Counter)
    by_dso = collections.Counter()
    for comm, ip, sym, dso in rows:
        k = key(ip, sym, dso)
        tables["all"][k] += 1
        if args.threads:
            # Numbered threads of one pool together (victory-thin-3 -> victory-thin-*).
            tables[re.sub(r"\d+$", "*", comm)][k] += 1
        by_dso["victory" if base <= ip < end else os.path.basename(dso) or "?"] += 1

    total = len(rows)
    print(f"{total} samples; the exe at {base:#x}")
    print("by module:")
    for dso, n in by_dso.most_common(15):
        print(f"  {100 * n / total:5.1f}%  {dso}")
    for name, table in sorted(tables.items(), key=lambda t: (t[0] != "all", -sum(t[1].values()))):
        n_all = sum(table.values())
        print(f"\n== {name}: {n_all} samples ({100 * n_all / total:.1f}%)")
        for k, n in table.most_common(args.top if name == "all" else 12):
            print(f"  {100 * n / n_all:5.1f}%  {k}")


if __name__ == "__main__":
    main()
