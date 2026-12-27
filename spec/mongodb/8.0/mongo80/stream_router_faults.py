"""Change stream controls confined to one mongos on the private router pair."""

from dataclasses import replace

from . import server_faults, server_routers, stream_recovery as recovery

SUITE = "change-streams/prose/router"
CONTROL = "client.fault_stream_router"
OPEN = "client.fault_stream_router_open"
STOP = "client.fault_stream_router_stop"
STATUS = "client.fault_stream_router_status"
CLEANUP = "client.fault_stream_router_cleanup"
PREFERENCE = "client.fault_stream_router_pref"
SUBSTITUTIONS = {recovery.OPEN: OPEN, recovery.STOP: STOP, recovery.STATUS: STATUS, recovery.CLEANUP: CLEANUP}


def route(call):
    if call.request.get("failPointControl"):
        return replace(call, rules=(CONTROL,))
    rules = tuple(SUBSTITUTIONS.get(key, key) for key in call.rules)
    request, fields = call.request, call.expect.fields
    if call.command == "aggregate":
        request = {**request, "watchPreference": "nearest"}
    events = []
    for event in fields["events"]:
        if event["name"] == "aggregate":
            command = event["command"]
            body = {**command.fields, "$readPreference": {"mode": "nearest"}}
            event = {**event, "command": replace(command, fields=body)}
            rules = (*rules, PREFERENCE)
        events.append(event)
    return replace(call, rules=rules, request=request, expect=replace(call.expect, fields={**fields, "events": events}))


def histories():
    for plan in (recovery.opening(), recovery.continuation(cleanup=False, pending=False),
                 recovery.continuation(cleanup=True, pending=False)):
        yield replace(plan, name="router-" + plan.name, steps=tuple(map(route, plan.steps)),
                      profile=server_routers.PROFILE, suite=SUITE)


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite == SUITE
