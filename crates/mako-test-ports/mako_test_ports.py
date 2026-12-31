"""Python interface to mako-test-ports for the process launchers.

The shared reservation is the exclusive kernel UDP bind used by src/lib.rs.
No shared temporary directory or running allocator process is required.
"""

import atexit
import errno
from functools import cache
import os
from pathlib import Path
import socket

_FIRST = 16384
_COUNT = 26000 - _FIRST
_claims = []


@atexit.register
def _release():
    for claim in _claims:
        claim.close()


def _start():
    return (os.getpid() * 127 + len(_claims)) % _COUNT


def _automatic_ports(local, reserved):
    """Linux excludes reserved ports from both bind(0) and implicit connects."""
    low, high = map(int, local.split())
    automatic = set(range(max(low, _FIRST), min(high + 1, _FIRST + _COUNT)))
    for entry in reserved.strip().split(","):
        if not automatic or not entry:
            break
        start, _, end = entry.partition("-")
        automatic.difference_update(range(int(start), int(end or start) + 1))
    return automatic


@cache
def _automatic():
    ipv4 = Path("/proc/sys/net/ipv4")
    return _automatic_ports((ipv4 / "ip_local_port_range").read_text(),
                            (ipv4 / "ip_local_reserved_ports").read_text())


def listener(saved=None):
    """Return a bound TCP socket. Keep its UDP reservation after handoff."""
    start = _start()
    for i in range(_COUNT):
        endpoint = saved or ("127.0.0.1", _FIRST + (start + i) % _COUNT)
        if not saved and endpoint[1] in _automatic():
            continue
        claim = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        tcp = socket.socket()
        try:
            claim.bind(endpoint)
            if saved:
                tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            tcp.bind(endpoint)
        except OSError as error:
            tcp.close()
            claim.close()
            if saved or error.errno != errno.EADDRINUSE:
                raise
        else:
            _claims.append(claim)
            return tcp
    raise RuntimeError(f"no free loopback test ports in {_FIRST}-{_FIRST + _COUNT - 1} "
                       "outside automatic allocation (ip_local_port_range / ip_local_reserved_ports)")


def available_port():
    with listener() as tcp:
        return tcp.getsockname()[1]


def address():
    return f"127.0.0.1:{available_port()}"
