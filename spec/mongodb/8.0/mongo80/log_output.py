"""Default structured command log destinations on a fresh C client."""

from dataclasses import dataclass, replace

from . import command_logs as log, stable_client
from .client import Call, ClientHistory, event
from .terms import Bind, Contains, Kind, Ref, ok


CONFIGURE = "client.log_output_config"
OUTPUT = "client.log_output"
APPEND = "client.log_append"
FALLBACK = "client.log_fallback"
FILTER = "client.log_filter"
OVERRIDE = "client.log_override"
PREFIX = "driver-log-output-"
FILE = "messages.log"
BLOCKED = "unavailable"


@dataclass(frozen=True)
class Program(ClientHistory):
    path: str | None = None
    existing: bool = False
    level: str = "debug"


def record(first):
    fields = {"message": "Command started" if first else "Command succeeded",
              "commandName": "ping", "databaseName": "contract", "serverHost": "127.0.0.1"}
    for key in ("requestId", "operationId", "serverPort", "serverConnectionId"):
        kind = Kind.INTEGER if key in ("requestId", "operationId") else Kind.POSITIVE
        fields[key] = Bind(key, kind) if first else Ref(key, kind)
    payload = "command" if first else "reply"
    fields[payload] = Contains({"ping": 1, "$db": "contract"}) if first else ok()
    absent = ("reply" if first else "command", "failure", "serviceId", *log.CONTEXT)
    return {"level": "Debug", "component": "command", "entry": Contains(fields, absent)}


def program(name, rule, path, *, existing=False, level="debug"):
    calls = [log.local(log.OPTIONS + "new")]
    if rule == OVERRIDE:
        calls.append(log.local(log.OPTIONS + "set_max_level_for_component",
                               component="command", level="debug"))
    calls.extend((log.local(log.SET), log.local(log.OPTIONS + "destroy")))
    calls = [replace(c, rules=(CONFIGURE,)) for c in calls]
    cmd = {"ping": 1}
    args = {"api": "mongoc_client_command_simple", "database": "contract", "command": cmd}
    entries = {"stdout": [], "stderr": [], "file": []}
    if rule != FILTER:
        target = "file" if path == FILE else "stdout" if path and path.lower() == "stdout" else "stderr"
        entries[target] = [record(True), record(False)]
    entries["warned"] = rule == FALLBACK
    entries["fileExists"] = path == FILE and (existing or rule != FILTER)
    reply = {"success": True, "events": [event(cmd)], "reply": ok(), "logOutput": entries}
    calls.append(Call((rule,), "ping", args, Contains(reply, ("error",))))
    calls.append(replace(log.local(log.SET, clear=True), rules=(CONFIGURE,)))
    return Program(PREFIX + name, tuple(calls), path=path, existing=existing, level=level)


def histories():
    return list(stable_client.ordinary([
        program("default", OUTPUT, None),
        program("stderr", OUTPUT, "stderr"),
        program("stderr-case", OUTPUT, "StDeRR"),
        program("stdout", OUTPUT, "stdout"),
        program("stdout-case", OUTPUT, "STDout"),
        program("create", APPEND, FILE),
        program("append", APPEND, FILE, existing=True),
        program("directory", FALLBACK, BLOCKED),
        program("filtered", FILTER, FILE, level="warning"),
        program("override", OVERRIDE, FILE, level="off"),
    ]))
