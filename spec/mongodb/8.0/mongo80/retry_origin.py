"""Originating server of an error returned across multiple router attempts."""

from . import server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require

SUITE = "retry-origin"
APP = "attempt-origin"
NO = "NoWritesPerformed"
RETRY = "RetryableWriteError"
MODES = ("read_disabled", "write_disabled", "read_unavailable", "write_unavailable", "read_second",
         "write_second", "write_first_empty", "write_second_empty", "write_both_empty")


def history(mode):
    require(mode in MODES, "registered router error origin")
    write = mode.startswith("write")
    command = "insert" if write else "find"
    retry = not mode.endswith("disabled")
    unavailable = mode.endswith("unavailable")
    first = mode in ("write_first_empty", "write_both_empty")
    second = mode in ("write_second_empty", "write_both_empty")
    labels = ([RETRY] if write else []) + ([NO] if first else [])
    faults = [server_retries.fail(command, errorCode=code, errorLabels=errors, appName=APP)
              for code, errors in ((91, labels), (2, [NO] if second else []))]
    req = {"observer": "java", "origin": True, "command": command, "mode": mode, "appName": APP,
           "retry": retry, "unavailable": unavailable, "points": faults, "off": server_faults.OFF}
    attempts = 2 if retry and not unavailable else 1
    servers = list(range(attempts))
    chosen = 0 if attempts == 1 or second else 1
    expected = {"started": servers, "failed": servers, "codes": [91, 2][:attempts],
                "faults": [1, attempts - 1], "result": "server", "code": (91, 2)[chosen],
                "origin": chosen, "refused": unavailable}
    step = Check(command, req, ("client.retry_origin_" + mode,), Contains(expected))
    return Program("retry_origin_" + mode, (step,), server_routers.PROFILE, SUITE, 0)


def histories():
    return [history(mode) for mode in MODES]
