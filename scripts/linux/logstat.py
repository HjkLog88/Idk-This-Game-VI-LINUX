"""Sums up play logs of the layer (`victory-*.log`) so that runs can be compared:
the frame line and the lines that say where a frame goes, one value a second
each, as medians (and the 10th and 90th percentiles) over the seconds in which
the title drew a scene, not a menu or a loading screen.

    python -I scripts/linux/logstat.py [<log> ...] [--min-draws N] [--skip S] [--csv]

Without logs: the newest one in the Wine prefix's %LOCALAPPDATA%\\victory\\logs
($VICTORY_PREFIX, default ~/.local/share/victory-proton/pfx). Only the standard
library is used.
"""

import argparse
import csv
import datetime
import glob
import os
import re
import statistics
import sys

NUM = r"(-?[0-9]+(?:\.[0-9]+)?)"

# Each metric: name, the line it is in (a fixed part of its text), the pattern of
# its value(s) and how the value is worked out of the groups.
METRICS = [
    ("fps", "ms/frame (", NUM + r" fps, ", lambda g: float(g[0])),
    ("ms_frame", "ms/frame (", r" fps, " + NUM + r" ms/frame", lambda g: float(g[0])),
    ("draws", "ms/frame (", NUM + r" draws/frame", lambda g: float(g[0])),
    ("dropped_no_pipeline", "ms/frame (", r"dropped " + NUM + r" without a host pipeline", lambda g: float(g[0])),
    ("preparing_ms", "ms/frame (", r"ms/frame \(" + NUM + r" preparing", lambda g: float(g[0])),
    ("copies_ms", "ms/frame (", r"preparing: copies " + NUM + r" ms", lambda g: float(g[0])),
    (
        "thin_us_per_call",
        "(VICTORY_THIN): ",
        r"\(VICTORY_THIN\): " + NUM + r" in " + NUM + r" ms",
        lambda g: float(g[1]) * 1000.0 / float(g[0]) if float(g[0]) > 0 else None,
    ),
    ("thin_calls", "(VICTORY_THIN): ", r"\(VICTORY_THIN\): " + NUM + r" in ", lambda g: float(g[0])),
    ("title_wait_present_ms", "(VICTORY_ASYNC_SUBMIT)", NUM + r" ms at presents", lambda g: float(g[0])),
    ("submit_thread_ms", "(VICTORY_ASYNC_SUBMIT)", r"that thread worked " + NUM + r" ms", lambda g: float(g[0])),
    ("card_busy_pct", "the card's clock per frame", r"the card about " + NUM + r"% busy", lambda g: float(g[0])),
    (
        "write_watch_ms",
        "preparing per frame, the submitting thread",
        r"submissions: " + NUM + r" asking the write watch",
        lambda g: float(g[0]),
    ),
    (
        "descriptor_sync_ms",
        "descriptor records the title copied",
        r"that waited for a draw first, " + NUM + r" ms",
        lambda g: float(g[0]),
    ),
    ("descriptor_asking_ms", "descriptor records the title copied", NUM + r" ms asking", lambda g: float(g[0])),
]
COMPILED = [(name, key, re.compile(pattern), value) for name, key, pattern, value in METRICS]
FRAME_KEY = "ms/frame ("
EMULATED = re.compile(r"console CPU instructions emulated so far.* emulated=([0-9]+)")


def stamp(line):
    """The time a line was written, if it begins with one."""
    head = line.split(" ", 1)[0]
    try:
        return datetime.datetime.fromisoformat(head.replace("Z", "+00:00"))
    except ValueError:
        return None


def read(path):
    """The seconds of a log (each a dict of the metrics found since the last frame
    line, with that frame line's), the header's console and the rate of emulated
    console instructions (per second, or None)."""
    seconds = []
    pending = {}
    console = "?"
    emulated = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            if line.startswith("# console="):
                console = line.split()[1].split("=", 1)[1]
                continue
            m = EMULATED.search(line)
            if m:
                at = stamp(line)
                if at:
                    emulated.append((at, int(m.group(1))))
                continue
            for name, key, pattern, value in COMPILED:
                if key in line:
                    found = pattern.search(line)
                    if found:
                        v = value(found.groups())
                        if v is not None:
                            pending[name] = v
            if FRAME_KEY in line and "fps" in pending:
                seconds.append(pending)
                pending = {}
    rate = None
    if len(emulated) >= 2:
        (t0, n0), (t1, n1) = emulated[0], emulated[-1]
        span = (t1 - t0).total_seconds()
        if span > 0:
            rate = (n1 - n0) / span
    return seconds, console, rate


def percentile(values, q):
    values = sorted(values)
    if not values:
        return float("nan")
    k = (len(values) - 1) * q
    lo = int(k)
    hi = min(lo + 1, len(values) - 1)
    return values[lo] + (values[hi] - values[lo]) * (k - lo)


def newest_log():
    prefix = os.environ.get("VICTORY_PREFIX", os.path.expanduser("~/.local/share/victory-proton/pfx"))
    pattern = os.path.join(prefix, "drive_c/users/*/AppData/Local/victory/logs/*.log")
    logs = glob.glob(pattern)
    return [max(logs, key=os.path.getmtime)] if logs else []


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("logs", nargs="*", help="play logs (default: the newest in the prefix)")
    parser.add_argument("--min-draws", type=float, default=1000, help="seconds with fewer draws a frame are left out")
    parser.add_argument("--skip", type=int, default=0, help="scene seconds left out at the start of each log")
    parser.add_argument("--csv", action="store_true", help="one row of medians per log, as CSV")
    args = parser.parse_args()
    logs = args.logs or newest_log()
    if not logs:
        sys.exit("no logs given and none found in the prefix")

    rows = []
    for path in logs:
        seconds, console, rate = read(path)
        scene = [s for s in seconds if s.get("draws", 0) >= args.min_draws][args.skip :]
        row = {"log": os.path.basename(path), "console": console, "seconds": len(scene)}
        stats = {}
        for name, *_ in METRICS:
            values = [s[name] for s in scene if name in s]
            if values:
                stats[name] = (statistics.median(values), percentile(values, 0.1), percentile(values, 0.9))
                row[name] = round(stats[name][0], 2)
        row["emulated_per_s"] = round(rate, 1) if rate is not None else ""
        rows.append(row)
        if not args.csv:
            print(f"{row['log']}  console={console}  scene seconds={len(scene)} (of {len(seconds)}, draws >= {args.min_draws:.0f})")
            for name, (median, p10, p90) in stats.items():
                print(f"  {name:24} {median:10.2f}   p10 {p10:10.2f}   p90 {p90:10.2f}")
            print(f"  {'emulated_per_s':24} {row['emulated_per_s'] if rate is not None else '-':>10}")
            print()
    if args.csv:
        names = ["log", "console", "seconds"] + [name for name, *_ in METRICS] + ["emulated_per_s"]
        out = csv.DictWriter(sys.stdout, fieldnames=names, restval="")
        out.writeheader()
        out.writerows(rows)


if __name__ == "__main__":
    main()
