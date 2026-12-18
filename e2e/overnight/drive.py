#!/usr/bin/env python3
"""Send automation lines to a running `patina --automation-port` and print each reply.

    python3 e2e/overnight/drive.py [--port 7878] [--max 1500] FILE|-

Blank lines and lines starting with '#' are skipped. Each command is printed
as '> cmd (seconds)' followed by its JSON reply (cut to --max characters).
Every full reply is also appended to $OUT/logs/drive.log
(OUT defaults to test-data/overnight).
"""
import argparse
import os
import socket
import sys
import time

ap = argparse.ArgumentParser()
ap.add_argument("--port", type=int, default=7878)
ap.add_argument("--max", type=int, default=1500)
ap.add_argument("--timeout", type=float, default=300)
ap.add_argument("file")
a = ap.parse_args()

src = sys.stdin if a.file == "-" else open(a.file)
lines = [l.rstrip("\n") for l in src if l.strip() and not l.lstrip().startswith("#")]
out = os.environ.get("OUT", "test-data/overnight")
os.makedirs(os.path.join(out, "logs"), exist_ok=True)
log = open(os.path.join(out, "logs", "drive.log"), "a")

s = socket.create_connection(("127.0.0.1", a.port), timeout=a.timeout)
f = s.makefile("rwb")
for cmd in lines:
    t0 = time.time()
    f.write((cmd + "\n").encode())
    f.flush()
    reply = f.readline().decode().strip()
    dt = time.time() - t0
    shown = reply if len(reply) <= a.max else reply[: a.max] + f"... [{len(reply)} chars]"
    print(f"> {cmd}  ({dt:.2f}s)\n{shown}")
    log.write(f"> {cmd}  ({dt:.2f}s)\n{reply}\n")
    log.flush()
