"""Driver connection logs for an isolated pool with one application connection."""

from . import fail_points, server_faults, server_retries
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Distance, Kind, Number, OneOf, require


SUITE = "pool-logging"
MODES = ("default", "options", "zero", "info", "idle", "stale", "disconnect", "timeout",
         "zero_idle", "zero_wait", "zero_size", "zero_minimum")
KEYS = ("minPoolSize", "maxPoolSize", "maxConnecting", "maxIdleTimeMS", "waitQueueTimeoutMS")
POOL = "Connection pool was closed"
STALE = "Connection became stale because the pool was cleared"
ERROR = "An error occurred while using the connection"
IDLE = "Connection has been available but unused for longer than the configured max idle time"
TIMEOUT = "Wait queue timeout elapsed without a connection becoming available"


def message(name, connection=None, **fields):
    if connection is not None:
        fields["driverConnectionId"] = connection
    return Contains({"message": "Connection " + name, "debug": True, "endpoint": True, **fields},
                    absent=("serviceId",))


def exchange(connection, fresh):
    out = [message("checkout started")]
    if fresh:
        out.extend((message("created", connection),
                    message("ready", connection, durationMS=Kind.NONNEGATIVE_NUMBER)))
    out.append(message("checked out", connection, durationMS=Kind.NONNEGATIVE_NUMBER))
    return out


def messages(mode, options, *, literal=True):
    if mode == "info":
        return []
    initial = [message("pool created", **{key: Number(value) for key, value in options.items()}),
               message("pool ready"), *exchange(1, True)]
    checkin = message("checked in", 1)
    final = message("pool closed")
    cleared = message("pool cleared")
    close = message("closed", 1, reason=POOL)
    if mode == "timeout":
        failed = message("checkout failed", reason=TIMEOUT, durationMS=Distance(110, 1200))
        return [*initial, message("checkout started"), failed, checkin, *exchange(1, False), checkin, close, final]
    if mode == "idle":
        expired = message("closed", 1, reason=IDLE if literal else Kind.NONEMPTY)
        start, *setup = exchange(2, True)
        tail = [*setup, message("checked in", 2), *exchange(2, False), message("checked in", 2),
                message("closed", 2, reason=POOL), final]
        return OneOf(tuple([*initial, checkin, *pair, *tail] for pair in ((expired, start), (start, expired))))
    if mode in ("stale", "disconnect"):
        reason = STALE if mode == "stale" else ERROR
        extra = {} if mode == "stale" else {"hasError": True}
        bad = message("closed", 1, reason=reason if literal else Kind.NONEMPTY, **extra)
        # The pool can become ready again before client shutdown.
        sequences = []
        for order in ((cleared, checkin, bad), (cleared, bad, checkin), (bad, cleared, checkin)):
            sequences.extend(([*initial, *order, final], [*initial, *order, message("pool ready"), final]))
        return OneOf(tuple(sequences))
    # Two application requests and one endSessions on shutdown.
    return [*initial, checkin, *exchange(1, False), checkin, *exchange(1, False), checkin, close, final]


def history(mode):
    require(mode in MODES, "registered pool logging mode")
    options = {}
    if mode in ("options", "zero"):
        options = dict(zip(KEYS, (1, 3, 3, 4750, 189) if mode == "options" else (0, 0, 3, 0, 0)))
    if mode.startswith("zero_"):
        name = {"zero_idle": "maxIdleTimeMS", "zero_wait": "waitQueueTimeoutMS",
                "zero_size": "maxPoolSize", "zero_minimum": "minPoolSize"}[mode]
        options[name] = 0
    if mode == "idle":
        options["maxIdleTimeMS"] = 120
    if mode == "timeout":
        options.update(maxPoolSize=1, waitQueueTimeoutMS=175)
    req = {"mode": mode, "options": options, "level": "INFO" if mode == "info" else "DEBUG",
           "pauseMS": 310 if mode == "idle" else 0}
    outcomes = ["ok", "timeout"] if mode == "timeout" else ["ok", "ok"]
    inject = mode in ("stale", "disconnect")
    if inject:
        fault = {"errorCode": 91} if mode == "stale" else {"closeConnection": True}
        req.update(install=server_retries.fail("find", **fault), off=server_faults.OFF)
        outcomes = ["shutdown" if mode == "stale" else "network"]
    commands = ["find"] if inject else ["find"] * outcomes.count("ok") + ["endSessions"]
    expected = Contains({"messages": messages(mode, options), "commands": commands,
                         "outcomes": outcomes, "faults": int(inject)})
    step = Check("find", req, ("client.pool_log_" + mode,), expected)
    if mode in ("idle", "stale"):
        lifecycle = Contains({**expected.fields, "messages": messages(mode, options, literal=False)})
        step = ComparedCall.alongside(Call(step.rules, "find", req, expected),
                                      "client.pool_log_" + mode + "_lifecycle", lifecycle)
    return Program("pool_log_" + mode, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(mode) for mode in MODES]
