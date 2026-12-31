"""Race offline servers against automatic TCP allocation on Linux loopback.

Cargo supplies addresses held by the Rust parent. For a separate negative
control on Linux >= 6.3 with the default ephemeral range, run
python3 -B crates/mako-test-ports/test_restarts.py --compare-github
"""

from contextlib import ExitStack
import errno
import multiprocessing
import socket
import struct
import sys

import mako_test_ports as ports

SERVERS, CLIENTS, ROUNDS = 4, 2, 3
PER_SERVER, PER_CLIENT = 64, 128
GITHUB = [(35101, 36999), (37401, 39999)]


def automatic(stack, band, destination=None):
    sock = stack.enter_context(socket.socket())
    if band:
        # IP_LOCAL_PORT_RANGE narrows just this socket's kernel allocation.
        low, high = band
        sock.setsockopt(socket.IPPROTO_IP, getattr(socket, "IP_LOCAL_PORT_RANGE", 51),
                        struct.pack("=I", low | (high << 16)))
    if destination:
        sock.connect(destination)
    else:
        sock.bind(("127.0.0.1", 0))
        sock.listen()
    port = sock.getsockname()[1]
    if band and not low <= port <= high:
        raise RuntimeError(f"host cannot allocate in {band}, got {port}")
    return port


def check_claim(port):
    # The TCP socket is gone. Force a collision on this exact port so the
    # test is independent of the starting offsets chosen by the allocators.
    try:
        with ports.listener(("127.0.0.1", port)):
            raise AssertionError(f"lost offline reservation for {port}")
    except OSError as error:
        if error.errno != errno.EADDRINUSE:
            raise


def servers(barrier, failures, index, band, old, parent):
    with ExitStack() as live:
        saved = list(parent)
        for _ in range(PER_SERVER - len(parent)):
            if old:
                saved.append(automatic(live, band))
            else:
                sock = live.enter_context(ports.listener())
                sock.listen()
                saved.append(sock.getsockname()[1])
        for port in parent:
            sock = live.enter_context(socket.socket())
            sock.bind(("127.0.0.1", port))
            sock.listen()
        for _ in range(ROUNDS):
            barrier.wait()  # All servers started.
            live.close()
            if not old:
                check_claim(saved[0])  # Rust parent's claim in the Cargo test.
                check_claim(saved[-1])  # Python's claim.
            barrier.wait()  # All addresses offline.
            barrier.wait()  # Hold competing sockets open during restart.
            for port in saved:
                sock = live.enter_context(socket.socket())
                try:
                    sock.bind(("127.0.0.1", port))
                    sock.listen()
                except OSError as error:
                    if error.errno != errno.EADDRINUSE:
                        raise
                    failures[index] += 1
            barrier.wait()


def traffic(barrier, band):
    with ports.listener() as sink:
        sink.listen()
        for _ in range(ROUNDS):
            barrier.wait()
            barrier.wait()
            with ExitStack() as busy:
                for _ in range(PER_CLIENT):
                    automatic(busy, band, sink.getsockname())
                    busy.enter_context(sink.accept()[0])
                    automatic(busy, band)
                barrier.wait()
                barrier.wait()


def race(bands, old=False, parent=()):
    ctx = multiprocessing.get_context("fork")
    barrier = ctx.Barrier(SERVERS + CLIENTS, timeout=15)
    failures = ctx.Array("i", SERVERS)
    workers = [ctx.Process(target=servers, args=(
        barrier, failures, i, bands[i % len(bands)], old, parent[i::SERVERS]))
        for i in range(SERVERS)]
    workers.extend(ctx.Process(target=traffic, args=(barrier, bands[i % len(bands)]))
                   for i in range(CLIENTS))
    for worker in workers:
        worker.start()
    for worker in workers:
        worker.join()
    if any(worker.exitcode for worker in workers):
        raise RuntimeError("a port stress worker failed")
    print("bind(0)" if old else "reserved", "restart conflicts by process", list(failures),
          "total", sum(failures), "of", SERVERS * PER_SERVER * ROUNDS)
    return sum(failures)


if __name__ == "__main__":
    if sys.argv[1:] == ["--compare-github"]:
        if not race(GITHUB, old=True):
            raise AssertionError("control did not reproduce the race")
        conflicts = race(GITHUB)
    else:
        conflicts = race([None], parent=list(map(int, sys.argv[1:])))
    if conflicts:
        raise AssertionError(f"{conflicts} reserved addresses failed to restart")
