"""Lifecycle of the auxiliary analysis process for a single-threaded C client."""

from dataclasses import dataclass
from . import automatic_batches as batch, key_vault, stable_client
from .client import Call, ComparedCall
from .terms import Contains, Kind, require


IDLE = "--idleShutdownTimeoutSecs"
DEFAULT = IDLE + "=60"
QUIET = "--quiet"
MODES = {"default": (), "append": (QUIET,), "equals": (QUIET, IDLE + "=17"),
         "separate": (QUIET, IDLE, "17"), "integer": (QUIET, IDLE, 17),
         "bypass": (), "bypass-auto": (), "bypass-analysis": (), "shared-required": (),
         "retry": (), "down": (), "bypass-down": ()}
ARGS = "client.analysis_spawn"
INVALID = "client.analysis_args_type"
EXAMPLE = "client.analysis_integer_example"
SUPPRESS = "client.analysis_bypass"
NEED = "client.analysis_required"
RETRY = "client.analysis_retry"
ERROR = "client.analysis_selection"


@dataclass(frozen=True)
class Policy:
    fail: bool
    connect: bool
    spawn: bool
    selection_ms: int = 10_000
    connect_ms: int = 10_000
    try_once: bool = False
    cooldown: bool = False


def policy(*, automatic=True, analyze=True, bypass=False, loaded=False, required=False):
    require(all(type(x) is bool for x in (automatic, analyze, bypass, loaded, required)),
            "boolean process and library options")
    fail = required and not loaded
    connect = automatic and analyze and not loaded and not fail
    return Policy(fail, connect, connect and not bypass)


def arguments(values):
    require(type(values) is tuple and all(type(x) is str for x in values), "string array of process arguments")
    supplied = any(arg == IDLE or arg.startswith(IDLE + "=") for arg in values)
    return list(values) if supplied else [*values, DEFAULT]


def expected(mode, *, numeric_example=False):
    require(mode in MODES and (not numeric_example or mode == "integer"), "known auxiliary process schedule")
    setup = policy(automatic=mode != "bypass-auto", analyze=mode != "bypass-analysis",
                   bypass=mode in ("bypass", "bypass-down"), required=mode == "shared-required")
    invalid = mode == "integer" and not numeric_example
    enabled = not (invalid or setup.fail)
    connect = enabled and setup.connect
    unavailable = mode in ("down", "bypass-down")
    starts = (1 + int(unavailable)) if enabled and setup.spawn else 0
    groups = [] if unavailable or not enabled else [[0, 1]]
    write = batch.result(batch.COLLECTION, groups, enabled)
    receipts = []
    if starts:
        args = arguments(MODES["separate" if numeric_example else mode])
        receipts = [{"args": args, "redirected": True} for _ in range(starts)]
    connections = Kind.POSITIVE if unavailable else (2 if mode == "retry" else int(connect))
    retry = {"withinBudget": True} if mode == "retry" else {}
    return Contains({**write.fields, **retry, "tooLarge": False, "analysis": groups if connect else [],
                     "children": receipts, "connections": connections, "invalidArgs": invalid,
                     "libraryRequired": setup.fail, "selectionError": unavailable})


def program(mode):
    require(mode in MODES, "registered analysis schedule")
    req = {"api": batch.COLLECTION, "automaticBatch": True, "mode": "automatic",
           "padding": 8, "count": 2, "processCase": mode}
    rule = {"bypass": SUPPRESS, "bypass-auto": SUPPRESS, "bypass-analysis": SUPPRESS,
            "shared-required": NEED, "integer": INVALID, "retry": RETRY,
            "down": ERROR, "bypass-down": ERROR}.get(mode, ARGS)
    step = Call((rule,), "insert", req, expected(mode))
    if mode == "integer":
        step = ComparedCall.alongside(step, EXAMPLE, expected(mode, numeric_example=True))
    return key_vault.Program("analysis-" + mode, (stable_client.annotate(step, None),), key_vault.PROFILE)


def histories():
    return [program(mode) for mode in MODES]
