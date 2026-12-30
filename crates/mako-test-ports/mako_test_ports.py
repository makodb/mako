"""Python interface to mako-test-ports for the process launchers.

The shared reservation is the exclusive kernel UDP bind used by src/lib.rs.
No shared temporary directory or running allocator process is required.
"""

import atexit
import errno
import os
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


def listener(saved=None):
    """Return a bound TCP socket. Keep its UDP reservation after handoff."""
    start = _start()
    for i in range(_COUNT):
        endpoint = saved or ("127.0.0.1", _FIRST + (start + i) % _COUNT)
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
    raise RuntimeError("no free loopback test ports below 32768")


def available_port():
    with listener() as tcp:
        return tcp.getsockname()[1]


def address():
    return f"127.0.0.1:{available_port()}"
