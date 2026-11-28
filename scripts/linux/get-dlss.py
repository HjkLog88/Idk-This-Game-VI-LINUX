"""NVIDIA's files for DLSS and DLSS frame generation (Streamline's interposer and
plugins, about 70 MB), from NVIDIA's own GitHub, into the prefix's
%LOCALAPPDATA%\\victory\\nvidia-sdk, where `victory play` looks for them: what
`victory get-dlss` does on Windows (scripts/get-nvidia-sdks.ps1), which under
Wine cannot (its powershell.exe is a stub).

    python3 -I scripts/linux/get-dlss.py [--to DIR]

They are NVIDIA's, under NVIDIA's licences (saved beside them: read them); the
repository does not carry them. The release and the files are the ones
get-nvidia-sdks.ps1 names. Only the files are fetched, not the whole archive
(263 MB): its directory is at its end, and each file in it can be asked for by
its place. Only the standard library is used.
"""

import argparse
import io
import os
import re
import shutil
import sys
import tempfile
import urllib.request
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
AGENT = {"User-Agent": "get-nvidia-sdks"}


def wanted():
    """The Streamline release and the DLLs, from get-nvidia-sdks.ps1."""
    with open(os.path.join(HERE, "..", "get-nvidia-sdks.ps1"), encoding="utf-8-sig") as f:
        text = f.read()
    tag = re.search(r"\$StreamlineTag = '([^']+)'", text).group(1)
    dlls = re.findall(r"'([^']+\.dll)'", re.search(r"^\$dlls = (.*)$", text, re.M).group(1))
    return tag, dlls


class Remote(io.RawIOBase):
    """A file on a server, read in parts (HTTP ranges)."""

    def __init__(self, url):
        with urllib.request.urlopen(urllib.request.Request(url, method="HEAD", headers=AGENT)) as r:
            # Where the file really is (the download address redirects), and how long it is.
            self.url, self.size = r.geturl(), int(r.headers["Content-Length"])
        self.at = 0

    def readable(self):
        return True

    def seekable(self):
        return True

    def tell(self):
        return self.at

    def seek(self, offset, whence=io.SEEK_SET):
        self.at = {io.SEEK_SET: 0, io.SEEK_CUR: self.at, io.SEEK_END: self.size}[whence] + offset
        return self.at

    def readinto(self, buffer):
        n = min(len(buffer), self.size - self.at)
        if n <= 0:
            return 0
        ask = urllib.request.Request(self.url, headers={**AGENT, "Range": f"bytes={self.at}-{self.at + n - 1}"})
        with urllib.request.urlopen(ask) as r:
            if r.status != 206:
                raise OSError("the server does not give parts of the file")
            data = r.read(n)
        buffer[: len(data)] = data
        self.at += len(data)
        return len(data)


def take(archive, dlls, into):
    """The DLLs and the licences out of the archive into `into`, each under
    the part of its path from `bin/x64/` (or `license.txt`) on."""
    names = "|".join(re.escape(d) for d in dlls)
    want = re.compile(rf"(^|/)bin/x64/({names}|[^/]*license[^/]*\.txt)$|^([^/]+/)?license\.txt$", re.I)
    got = 0
    for item in archive.infolist():
        if not want.search(item.filename):
            continue
        # (count=1: after the empty match at the start, Python looks there again for a longer one.)
        rel = re.sub(r"^.*?(?=(bin/x64/|license\.txt$))", "", item.filename, count=1)
        to = os.path.join(into, *rel.split("/"))
        os.makedirs(os.path.dirname(to), exist_ok=True)
        with archive.open(item) as src, open(to + ".part", "wb") as dst:
            shutil.copyfileobj(src, dst, 1 << 20)
        os.replace(to + ".part", to)
        print(f"  {rel}  {item.file_size / 2**20:.1f} MB")
        got += 1
    return got


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    prefix = os.environ.get("VICTORY_PREFIX", os.path.expanduser("~/.local/share/victory-proton/pfx"))
    local = os.path.join(prefix, "drive_c", "users", "steamuser", "AppData", "Local", "victory")
    parser.add_argument("--to", default=os.path.join(local, "nvidia-sdk"), help="the nvidia-sdk folder")
    args = parser.parse_args()

    tag, dlls = wanted()
    streamline = os.path.join(args.to, "Streamline")
    bin_dir = os.path.join(streamline, "bin", "x64")
    print(f"NVIDIA Streamline {tag} with DLSS and frame generation, from github.com/NVIDIA-RTX/Streamline (about 70 MB):")
    missing = lambda: [d for d in dlls if not os.path.isfile(os.path.join(bin_dir, d))]
    if not missing():
        print(f"  all there already: {bin_dir}")
        return
    url = f"https://github.com/NVIDIA-RTX/Streamline/releases/download/{tag}/streamline-sdk-{tag}.zip"
    try:
        with zipfile.ZipFile(io.BufferedReader(Remote(url), 1 << 20)) as archive:
            take(archive, dlls, streamline)
    except (OSError, zipfile.BadZipFile) as e:
        print(f"  Taking the files out of the archive in place did not work ({e}).")
    if missing():
        print("  Getting the whole archive instead (263 MB) ...")
        with tempfile.TemporaryFile() as whole:
            with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT)) as r:
                shutil.copyfileobj(r, whole, 1 << 20)
            whole.seek(0)
            with zipfile.ZipFile(whole) as archive:
                take(archive, dlls, streamline)
    if missing():
        sys.exit(f"Not there after all: {', '.join(missing())}")
    print(f"  licences: {os.path.join(streamline, 'license.txt')} (Streamline) and the *.license.txt files in {bin_dir}")
    print("Done. They are used from the next start.")


if __name__ == "__main__":
    main()
