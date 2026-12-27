"""Generic BSON comments on logRotate, separate from its string parameter table."""

from dataclasses import replace

from . import rotation
from .client import simple_commands
from .locks import admin
from .terms import Binary, Bind, Kind, Ref, RotationEntries, ok, require, same_pattern


PREFIX = "driver-rotation_bson_"
OPTIONS = {"string": "control", "binary": Binary(b"wrong"), "boolean": False, "null": None, "int": 0}
ROTATE = "client.rotation_bson"
REOPEN = "client.rotation_bson_reopen"
WIRE = "log.rotation_bson"
SETTINGS = "client.rotation_settings"
RECORD = "client.rotation_record"


def histories():
    for profile, mode in rotation.MODES.items():
        for label, value in OPTIONS.items():
            for selector in ("server", 1):
                name = f"rotation_bson_{mode}_{label}_{selector}"
                yield rotation.recording(profile, selector, name, {"comment": value}, WIRE)


def generic_only(step, path):
    """Exclude only registered non-string controls from the manual string row."""
    return (path == "comment" and step.command == "logRotate" and WIRE in step.rules
            and type(step.request.get("comment")) is not str
            and any(same_pattern(h.steps[3], step) for h in histories()))


def programs():
    for profile in rotation.MODES:
        yield from monitored(profile)


def monitored(profile):
    # One command per client can rotate the active file. Enable full diagnostic
    # sampling on the same connection, then fetch the in-memory log after rotation.
    for label, value in OPTIONS.items():
        for selector in ("server", 1):
            setup, inspect = rotation.diagnostic(profile, selector, False).steps[:2]
            body = {"logRotate": selector, "comment": value}
            rotate = admin("log." + rotation.MODES[profile], body, ok())
            size = Bind("rotationLines", Kind.NONNEGATIVE)
            commands = RotationEntries(Ref(size.name), (rotate.request,))
            read = admin("log.sequence", {"getLog": "global"}, ok(totalLinesWritten=size, log=commands))
            name = "rotation_bson_" + label + "_" + str(selector)
            if profile == rotation.REOPEN:
                name += "_reopen"
            plan = simple_commands(name, SETTINGS, [setup, inspect, rotate, read])
            rules = (SETTINGS, SETTINGS, REOPEN if profile == rotation.REOPEN else ROTATE, RECORD)
            steps = tuple(replace(step, rules=("client.monitor", rule))
                          for step, rule in zip(plan.steps, rules, strict=True))
            yield replace(plan, profile=profile, steps=steps)


def action(step):
    require((ROTATE in step.rules) != (REOPEN in step.rules) and step.command == "logRotate",
            "one rotation per private client")
    rotate = admin("log.reopen" if REOPEN in step.rules else "log.rename", step.request["command"], ok())
    return replace(rotate, rules=(*rotate.rules, "log.diagnostic"))


def verify(step, before, after):
    rotation.verify(action(step), before, after)
