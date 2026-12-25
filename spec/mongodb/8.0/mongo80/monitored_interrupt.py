"""One C command pending on a private fsync lock, with a separate observing client."""

from dataclasses import dataclass

from . import interrupt, operator_trials, stable_client
from .client import Call, ClientHistory
from .terms import Contains, Kind, OneOf, require


NAME = "driver-monitor_interruption"
RULE = "client.interrupt_socket"


@dataclass(frozen=True)
class Observe(Call):
    previous: Contains
    window: int


@dataclass(frozen=True)
class Writer(Call):
    start_before: int


def completed(reply, started):
    return Contains({"events": [started], "success": True, "reply": reply}, ("error",))


def history():
    calls = []
    for s in interrupt.interrupted().steps:
        require(s.sequence is None, "inline application commands")
        req, started = operator_trials.simple_command(s, "standalone")
        args = (("client.monitor", RULE), s.command, req)
        if s.pending:
            require(s.command == "currentOp", "single active operation")
            waiting = Call(*args, completed(s.pending, started))
            pending = stable_client.annotate(waiting, None).expect
            call = Observe(*args, completed(s.expect, started), pending, 10)
        elif s.start_before:
            require(s.command == "insert" and s.start_before == 4, "one overlapping writer")
            # A successful raw command status can still report one interrupted write.
            error = Contains({"domain": "server", "code": 11601, "message": Kind.NONEMPTY})
            rejected = Contains({"success": False, "reply": operator_trials.failure(11601), "error": error})
            failed = Contains({"success": True, "reply": s.expect.choices[1]}, ("error",))
            expect = Contains({"events": [started], "outcome": OneOf((rejected, failed))})
            call = Writer(*args, expect, s.start_before)
        elif s.command == "killOp" and req["database"] != "admin":
            call = Call(*args, operator_trials.server_failure(operator_trials.failure(None), started))
        else:
            call = Call(*args, completed(s.expect, started))
        calls.append(stable_client.annotate(call, None))
    return ClientHistory(NAME, tuple(calls))
