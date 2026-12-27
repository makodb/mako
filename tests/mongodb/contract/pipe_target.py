"""Bounded POSIX FIFO producers for the isolated MongoDB compute profile."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
import errno
import os
import stat
from threading import Event
import time

import bsoncodec
from mongo80 import external_pipes as pipes
from mongo80.terms import Violation, same_pattern


def arguments(data):
    root = data.resolve() / "external"
    root.mkdir(mode=0o700)
    return ["--setParameter", "enableComputeMode=true", "--setParameter", "externalPipeDir=" + str(root) + "/"]


def produce(path, payload, stop):
    # Readers can open the second input only after the first has reached
    # EOF. Never wait indefinitely for a reader if the command failed.
    deadline = time.monotonic() + 12
    while not stop.is_set() and time.monotonic() < deadline:
        try:
            fd = os.open(path, os.O_WRONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        except OSError as exc:
            if exc.errno != errno.ENXIO:
                raise
            stop.wait(0.005)
            continue
        try:
            if not stat.S_ISFIFO(os.fstat(fd).st_mode) or len(payload) > os.fpathconf(fd, "PC_PIPE_BUF"):
                raise Violation("expected a bounded private FIFO")
            if os.write(fd, payload) != len(payload):
                raise Violation("short write to private FIFO")
            return
        finally:
            os.close(fd)
    raise Violation("external BSON feed had no reader")


@contextmanager
def feeds(deployment, step):
    if (deployment.profile != pipes.PROFILE or type(step) is not pipes.Input or
            not any(same_pattern(candidate, step) for plan in pipes.histories() for candidate in plan.steps
                    if type(candidate) is pipes.Input)):
        raise ValueError("invalid external input fixture")
    root = deployment.data.resolve() / "external"
    if root.is_symlink() or not root.is_dir():
        raise ValueError("missing private input directory")
    with ExitStack() as cleanup:
        paths = []
        for name, rows in step.feeds:
            if name not in (pipes.FIRST, pipes.SECOND):
                raise ValueError("unregistered external input name")
            path = root / name
            os.mkfifo(path, 0o600)
            cleanup.callback(path.unlink, missing_ok=True)
            paths.append((path, b"".join(bsoncodec.encode(row) for row in rows)))
        stop = Event()
        with ThreadPoolExecutor(max_workers=len(paths)) as pool:
            try:
                workers = [pool.submit(produce, path, data, stop) for path, data in paths]
                yield
                for worker in workers:
                    worker.result()
            finally:
                stop.set()
