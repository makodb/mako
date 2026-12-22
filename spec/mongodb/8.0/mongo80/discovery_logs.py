"""Require discovery notifications with no application command messages for discovery."""

from dataclasses import replace

from . import apm, command_logs, descriptions, stable_client
from .client import Call, ClientHistory, event
from .terms import Contains, Kind, Number, ok, require


HANDSHAKE = "no-handshake-messages"
HEARTBEAT = "no-heartbeat-messages"
SUITES = (HANDSHAKE, HEARTBEAT)
CHANGED = "mongoc_apm_set_server_changed_cb"
BEAT = "mongoc_apm_set_server_heartbeat_succeeded_cb"
NOTICE = "client.discovery_notice"
QUIET = "client.discovery_quiet"
OPEN = "client.discovery_ping"


def notifications():
    heartbeat = {"context": True, "host": True, "duration": Kind.COUNTER, "awaited": False,
                 "reply": ok(maxWireVersion=Number(25, True))}
    transition = {"context": True, "host": True, "previous_description": "Unknown", "new_description": "Standalone"}
    return [{"mongoc_apm_server_heartbeat_succeeded_get_" + k: v for k, v in heartbeat.items()},
            {"mongoc_apm_server_changed_get_" + k: v for k, v in transition.items()}]


def select():
    calls = []
    for i, call in enumerate(descriptions.select_id(write=False)):
        extra = {"observeLogs": True, "observeApm": True, "observeDiscovery": True}
        fields = {**call.expect.fields, "logs": [], "callbacks": [], "discovery": notifications() if not i else []}
        calls.append(replace(call, rules=(*call.rules, QUIET), request={**call.request, **extra},
                             expect=replace(call.expect, fields=fields)))
    return calls


def ping(initial, command):
    sent = event(command)
    response = {"callbacks": apm.pair(sent, 0, ok(), None), "events": [sent], "reply": ok(), "success": True,
                "discovery": notifications() if initial else []}
    request = {"api": "mongoc_database_command_simple", "command": command, "database": "contract",
               "observeApm": True, "observeDiscovery": True}
    call = Call(("client.monitor", "client.apm_pair", OPEN), "ping", request, Contains(response, ("error",)))
    return command_logs.observe(stable_client.annotate(call, None), command=command)


def published(vector):
    require(set(vector) == {"suite", "testIndex", "command"} and vector["suite"] in SUITES
            and type(vector["testIndex"]) is int and vector["testIndex"] == 0 and vector["command"] == {"ping": 1},
            "published discovery logging inputs")
    initial = vector["suite"] == HANDSHAKE
    hooks = (apm.NEW, *apm.HOOKS, CHANGED, BEAT, apm.INSTALL, apm.FREE)
    calls = [replace(apm.registration(api), rules=("client.apm_copy", NOTICE)) for api in hooks]
    calls.extend(command_logs.install())
    if not initial:
        calls.extend(select())
    calls.append(ping(initial, vector["command"]))
    calls.append(command_logs.local(command_logs.SET, clear=True))
    calls.append(apm.registration(apm.INSTALL, clear=True))
    return ClientHistory("driver-logs_" + vector["suite"], tuple(calls))
