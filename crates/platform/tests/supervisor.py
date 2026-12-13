"""Exercise the real Linux media supervisor without a database or external tools."""
from contextlib import contextmanager
from pathlib import Path
import select
import socket
import struct
import subprocess
import sys
import tempfile
import time

from backend_support import BIN


def frame(ms):
    deadline = time.clock_gettime_ns(time.CLOCK_BOOTTIME) // 1_000_000 + ms
    return struct.pack("=Q", deadline)


@contextmanager
def supervisor(media, code, timeout=3000):
    parent, control = socket.socketpair()
    parent.settimeout(4)
    bootstrap = "import os,sys; os.dup2(int(sys.argv[1]),4); os.execv(sys.argv[2],sys.argv[2:])"
    args = [sys.executable, "-c", bootstrap, str(control.fileno()), BIN / "audiobook-worker",
            "--probe-supervisor", media, "1", str(timeout), "40", sys.executable, "-c", code]
    with parent, control, subprocess.Popen(args, pass_fds=(control.fileno(),), stdout=subprocess.PIPE) as child:
        control.close()
        try:
            assert parent.recv(1) == b"L"
            yield parent, child
        finally:
            parent.close()
            try:
                child.wait(timeout=4)
            except subprocess.TimeoutExpired:
                child.kill()
                raise
            assert (media / "tracks/.probe-slots/1").read_bytes() == b"0"


def check(media):
    slot = media / "tracks/.probe-slots/1"
    slot.parent.mkdir(parents=True)
    slot.write_bytes(b"0")
    with supervisor(media, "raise SystemExit(7)") as (control, child):
        data = frame(2000)
        control.sendall(data[:3])
        time.sleep(.04)
        assert slot.read_bytes() == b"0" and child.poll() is None
        control.sendall(data[3:])
        assert child.wait(timeout=3) == 7
    with supervisor(media, "raise SystemExit(7)") as (control, child):
        control.sendall(frame(2000)[:2])
        control.close()
        assert child.wait(timeout=1) == 125
    with supervisor(media, "import time; time.sleep(3)", timeout=160) as (control, child):
        control.sendall(frame(2000))
        assert child.wait(timeout=2) == 124
    with supervisor(media, "import time; time.sleep(.5)") as (control, child):
        control.sendall(frame(250))
        time.sleep(.08)
        control.sendall(frame(2000))
        assert child.wait(timeout=3) == 0
    # The supervisor must reap descendants even if the worker vanishes while
    # a media tool owns the slot and the descendant is in its own session.
    code = """import os, subprocess, sys, time
p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(5)"], start_new_session=True)
print(os.getpid(), p.pid, flush=True)
time.sleep(5)
"""
    with supervisor(media, code) as (control, child):
        control.sendall(frame(2500))
        assert select.select([child.stdout], [], [], 2)[0]
        pids = child.stdout.readline().split()
        assert len(pids) == 2 and slot.read_bytes() == b"1"
        control.close()
        assert child.wait(timeout=2) == 125
        assert all(not Path(f"/proc/{int(pid)}").exists() for pid in pids)
    print("Probe handshake, partial frames, deadlines, renewal, worker exit and descendant cleanup passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-supervisor-") as directory:
        check(Path(directory))
