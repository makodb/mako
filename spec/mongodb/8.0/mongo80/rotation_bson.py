"""Generic BSON comments on logRotate, separate from its string parameter table."""

from dataclasses import replace

from . import rotation
from .client import simple_commands
from .locks import admin
from .terms import Binary, Bind, Kind, Ref, RotationEntries, ok, require


PREFIX = "driver-rotation_bson_"
OPTIONS = {"string": "control", "binary": Binary(b"wrong"), "boolean": False, "null": None, "int": 0}
ROTATE = "client.rotation_bson"
SETTINGS = "client.rotation_settings"
RECORD = "client.rotation_record"


def programs():
    # One command per client can rotate the active file. Enable full diagnostic
    # sampling on the same connection, then fetch the in-memory log after rotation.
    for label, value in OPTIONS.items():
        for selector in ("server", 1):
            setup, inspect = rotation.diagnostic(rotation.RENAME, selector, False).steps[:2]
            body = {"logRotate": selector, "comment": value}
            rotate = admin("log.rename", body, ok())
            size = Bind("rotationLines", Kind.NONNEGATIVE)
            commands = RotationEntries(Ref(size.name), (rotate.request,))
            read = admin("log.sequence", {"getLog": "global"}, ok(totalLinesWritten=size, log=commands))
            name = "rotation_bson_" + label + "_" + str(selector)
            plan = simple_commands(name, SETTINGS, [setup, inspect, rotate, read])
            rules = (SETTINGS, SETTINGS, ROTATE, RECORD)
            steps = tuple(replace(step, rules=("client.monitor", rule))
                          for step, rule in zip(plan.steps, rules, strict=True))
            yield replace(plan, profile=rotation.RENAME, steps=steps)


def verify(step, before, after):
    require(ROTATE in step.rules and step.command == "logRotate", "one rotation per private client")
    rotate = admin("log.rename", step.request["command"], ok())
    rotation.verify(replace(rotate, rules=(*rotate.rules, "log.diagnostic")), before, after)
