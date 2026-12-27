"""The pinned C driver's structured logging options in private processes."""

from dataclasses import dataclass

from .client import Call, ClientHistory
from .driver_runtime import LIFE, call as lifetime
from .terms import Contains, Long, require


SUITE = "log-settings"
NAMES, LEVELS, LENGTH = ("client.log_setting_" + k for k in ("names", "levels", "length"))
LEVEL = {name: i for i, name in enumerate(("emergency", "alert", "critical", "error", "warning",
                                           "notice", "informational", "debug", "trace"))}
LEVEL.update(off=0, warn=4, info=6)
COMPONENT = {"command": 0, "topology": 1, "serverselection": 2, "connection": 3}
KEYS = ("COMMAND", "TOPOLOGY", "SERVER_SELECTION", "CONNECTION")
MAX_LENGTH = 2**31 - 1 - 4096
LIMIT = "MAX_DOCUMENT_LENGTH"


@dataclass(frozen=True)
class Program(ClientHistory):
    environment: tuple = ()


def call(api, rule, *, success=True, fields=None, **output):
    req = {"api": "mongoc_structured_log_" + api, **(fields or {})}
    result = Contains({"events": [], "returned": True, "success": success, **output}, ("error",))
    return Call((rule,), None, req, result)


def name_calls():
    for kind, mapping, unknown, initial in (("level", LEVEL, ("", "log", " info"), 5),
                                           ("component", COMPONENT, ("", "server_selection", "driver"), 3)):
        for name in (*mapping, *unknown):
            yield call("get_named_" + kind, NAMES, fields={"name": name.swapcase()},
                       success=name in mapping, value=mapping.get(name, initial))


def settings(env, previous, length):
    levels = list(previous)
    accepted = True
    for key in ("ALL", *KEYS):
        level = LEVEL.get(env.get(key, "").lower())
        if level is None:
            accepted = False
        elif key == "ALL":
            levels = [level] * len(KEYS)
        else:
            levels[KEYS.index(key)] = level
    limit = env.get(LIMIT)
    if limit is None:
        return levels, accepted, length, True
    if limit.lower() == "unlimited":
        return levels, accepted, MAX_LENGTH, True
    if limit.isascii() and limit.isdecimal() and int(limit) <= MAX_LENGTH:
        return levels, accepted, int(limit), True
    require(limit in ("-1", "42x", str(MAX_LENGTH + 1)), "declared invalid document limit")
    return levels, accepted, length, False


def getters(levels, length):
    for i, level in enumerate(levels):
        yield call("opts_get_max_level_for_component", LEVELS, fields={"component": i}, level=level)
    yield call("opts_get_max_document_length", LENGTH, length=Long(length))


def options(env):
    yield call("opts_new", LEVELS)
    levels, _, length, _ = settings(env, [LEVEL["warning"]] * len(KEYS), 1000)
    yield from getters(levels, length)
    yield call("opts_set_max_level_for_all_components", LEVELS)
    yield call("opts_set_max_document_length", LENGTH, fields={"length": 37})
    levels = [LEVEL["emergency"]] * len(KEYS)
    yield from getters(levels, 37)
    levels, valid, length, parsed = settings(env, levels, 37)
    yield call("opts_set_max_levels_from_env", LEVELS, success=valid)
    yield call("opts_set_max_document_length_from_env", LENGTH, success=parsed)
    yield from getters(levels, length)
    yield call("opts_destroy", LEVELS)


def histories():
    complete = {"ALL": "debug", "COMMAND": "nOtIcE", "TOPOLOGY": "info",
                "SERVER_SELECTION": "warn", "CONNECTION": "off"}
    cases = {"names": None, "empty": {}, "zero": {"ALL": "alert", LIMIT: "0"},
             "overrides": {**complete, LIMIT: "73"}, "unlimited": {"CONNECTION": "TRACE", LIMIT: "UnLimited"},
             "bad_global": {**complete, "ALL": "unknown", LIMIT: "-1"},
             "bad_component": {**complete, "SERVER_SELECTION": "invalid", LIMIT: "42x"},
             "maximum": {"COMMAND": "ERROR", LIMIT: str(MAX_LENGTH)},
             "oversize": {"ALL": "warn", "TOPOLOGY": "info", LIMIT: str(MAX_LENGTH + 1)}}
    programs = []
    for name, env in cases.items():
        calls = name_calls() if env is None else options(env)
        steps = (lifetime("init", LIFE), *calls, lifetime("cleanup", LIFE))
        program = Program("driver-log-settings-" + name, steps, profile="driver-local",
                          environment=tuple(("MONGODB_LOG_" + k, v) for k, v in (env or {}).items()))
        programs.append(program)
    return programs
