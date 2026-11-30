#!/usr/bin/env python3
"""Records the game: scripts/linux/play.sh --record starts this beside it.

The layer (VICTORY_RECORD=127.0.0.1:<port>, crates/victory-gpu/src/recorder.rs) sends each frame the
title rendered, as raw pixels at a steady 30 a second, over TCP. Each connection is one file: ffmpeg
reads the frames straight from the socket and encodes them on the card (NVENC: HEVC, else H.264; x264
on the CPU if there is no NVENC), with the game's sound beside them.

The sound: a sink of its own ("VIctory recording"), played on to the default output through a loopback
so it is still heard, and recorded from its monitor; the game's streams are moved onto it as they
appear. Other programs' sound is not recorded. --audio all records the whole desktop's (the default
output's monitor), --audio none none.

Files: ~/Videos/victory/victory-<date>-<time>.mkv (Matroska: a file cut short, by a crash or a power
cut, still plays up to there). Ends when the game is gone (no victory-linux*.exe process for 10 s).
"""

import argparse
import datetime
import os
import re
import signal
import socket
import subprocess
import sys
import threading
import time

SINK = "victory_recording"
HEADER = 64


def run(*args):
    return subprocess.run(args, capture_output=True, text=True, check=False)


def game_running():
    return run("pgrep", "-f", r"victory-linux[-a-z]*\.exe").returncode == 0


class Sound:
    """The recording sink and its loopback, made at the start and unloaded at the end."""

    def __init__(self, mode):
        self.mode, self.modules, self.source = mode, [], None
        if mode == "none" or not run("pactl", "info").stdout:
            self.mode = "none"
            return
        if mode == "all":
            default = run("pactl", "get-default-sink").stdout.strip()
            self.source = f"{default}.monitor" if default else None
            return
        sink = run(
            "pactl", "load-module", "module-null-sink", f"sink_name={SINK}",
            "sink_properties=device.description=VIctory-recording", "rate=48000", "channels=2",
        )
        if sink.returncode != 0:
            print(f"record.py: no sink of its own ({sink.stderr.strip()}); recording the whole desktop's sound")
            self.mode = "all"
            self.__init__("all")
            return
        self.modules.append(sink.stdout.strip())
        loop = run(
            "pactl", "load-module", "module-loopback", f"source={SINK}.monitor", "latency_msec=40",
            "source_dont_move=true",
        )
        if loop.returncode == 0:
            self.modules.append(loop.stdout.strip())
        self.source = f"{SINK}.monitor"
        threading.Thread(target=self.move_game_streams, daemon=True).start()

    def move_game_streams(self):
        """Moves the game's playback streams onto the recording sink as they appear (Wine names them after
        its process: victory-linux.exe; once moved they stay)."""
        moved = set()
        while True:
            current, keep = None, {}
            for line in run("pactl", "list", "sink-inputs").stdout.splitlines():
                m = re.match(r"Sink Input #(\d+)", line)
                if m:
                    current = m.group(1)
                elif current and re.search(r'application\.(name|process\.binary) = ".*(victory|wine|game_scarlett)', line, re.I):
                    keep[current] = True
            for index in keep:
                if index not in moved and run("pactl", "move-sink-input", index, SINK).returncode == 0:
                    moved.add(index)
                    print(f"record.py: the game's sound stream {index} is recorded")
            time.sleep(1)

    def close(self):
        for module in reversed(self.modules):
            run("pactl", "unload-module", module)
        self.modules = []


def encoder():
    have = run("ffmpeg", "-hide_banner", "-encoders").stdout
    for name, options in (
        ("hevc_nvenc", ["-preset", "p4", "-tune", "hq", "-rc", "vbr", "-cq", "24", "-b:v", "0"]),
        ("h264_nvenc", ["-preset", "p4", "-tune", "hq", "-rc", "vbr", "-cq", "23", "-b:v", "0"]),
    ):
        if f" {name} " in have:
            return [name, *options]
    return ["libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p"]


def record(conn, header, out_dir, sound, video):
    fields = header.decode("ascii", "replace").split()
    if len(fields) != 5 or fields[0] != "VICTORY-RECORD":
        print(f"record.py: not a recording ({header!r})")
        return
    _, width, height, pixel_format, fps = fields
    name = datetime.datetime.now().strftime("victory-%Y%m%d-%H%M%S.mkv")
    path = os.path.join(out_dir, name)
    command = [
        "ffmpeg", "-hide_banner", "-loglevel", "warning", "-nostdin",
        "-thread_queue_size", "64", "-f", "rawvideo", "-pix_fmt", pixel_format,
        "-video_size", f"{width}x{height}", "-framerate", fps, "-i", "pipe:0",
    ]
    if sound.source:
        command += ["-thread_queue_size", "1024", "-f", "pulse", "-i", sound.source, "-map", "0:v", "-map", "1:a"]
    command += ["-c:v", video[0], *video[1:]]
    if sound.source:
        # The sound's times are the clock's, the frames' count from 0 (both begin as the first frame comes);
        # the sound never ends by itself: the file does with the frames.
        command += ["-af", "asetpts=PTS-STARTPTS", "-c:a", "aac", "-b:a", "192k", "-shortest"]
    command.append(path)
    print(f"record.py: recording {width}x{height} at {fps} fps ({video[0]}) to {path}")
    # The socket itself is ffmpeg's input: nothing copies the frames here.
    with subprocess.Popen(command, stdin=conn.fileno()) as ffmpeg:
        conn.close()
        ffmpeg.wait()
    print(f"record.py: {path} done ({os.path.getsize(path) // (1 << 20) if os.path.exists(path) else 0} MB)")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--port", type=int, default=47520)
    parser.add_argument("--out", default=os.path.expanduser("~/Videos/victory"))
    parser.add_argument("--audio", choices=("game", "all", "none"), default="game")
    o = parser.parse_args()
    os.makedirs(o.out, exist_ok=True)
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        listener.bind(("127.0.0.1", o.port))
    except OSError as e:
        sys.exit(f"record.py: port {o.port} is taken ({e}); not recording")
    listener.listen(1)
    listener.settimeout(1)
    sound, video = Sound(o.audio), encoder()
    stop = threading.Event()
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, lambda *_: stop.set())
    workers, gone_since, seen = [], None, False
    try:
        while not stop.is_set():
            try:
                conn, _ = listener.accept()
            except socket.timeout:
                running = game_running()
                seen |= running
                gone_since = None if running else (gone_since or time.monotonic())
                # Gone for 10 s (a restart from the settings menu starts another at once), or never seen in 2 minutes.
                if gone_since and time.monotonic() - gone_since > (10 if seen else 120):
                    break
                continue
            conn.settimeout(None)
            header = b""
            while len(header) < HEADER:
                part = conn.recv(HEADER - len(header))
                if not part:
                    break
                header += part
            if len(header) < HEADER:
                conn.close()
                continue
            worker = threading.Thread(target=record, args=(conn, header, o.out, sound, video))
            worker.start()
            workers.append(worker)
    finally:
        for worker in workers:
            worker.join()
        sound.close()


if __name__ == "__main__":
    main()
