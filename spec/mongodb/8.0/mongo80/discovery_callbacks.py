"""Single-threaded discovery through selection and explicit client destruction."""

from dataclasses import replace

from . import apm, descriptions, discovery_logs, stable_client, topology_events
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, require


SUITE = "discovery-callbacks"
TABLE, FIRST, ERROR, CLOSE = ("client.discovery_" + name for name in ("table", "first", "failed", "close"))
RULES = frozenset((TABLE, FIRST, ERROR, CLOSE))
PHASES = ("topology_opening", "topology_changed", "topology_closed",
          "server_opening", "server_changed", "server_closed",
          "server_heartbeat_started", "server_heartbeat_succeeded", "server_heartbeat_failed")
HOOKS = tuple("mongoc_apm_set_" + name + "_cb" for name in PHASES)
ID = topology_events.ID


def event(phase, **fields):
    require(phase in PHASES, "known discovery callback")
    values = {"context": True}
    if phase.startswith("server_"):
        values["host"] = True
    if phase.startswith("server_heartbeat_"):
        values["awaited"] = False
    else:
        values["topology_id"] = Bind(ID.name, ID.kind) if phase == "topology_opening" else ID
    return {"mongoc_apm_" + phase + "_get_" + name: value for name, value in {**values, **fields}.items()}


def topology(before, after):
    return event("topology_changed", previous_description=before, new_description=after)


def opening(failed):
    events = [event("topology_opening"), topology("Unknown", "Single"), event("server_opening"),
              event("server_heartbeat_started")]
    if failed:
        error = Contains({"clientDomain": True, "connectCode": True, "message": Kind.NONEMPTY})
        events.append(event("server_heartbeat_failed", duration=Kind.COUNTER, error=error))
    else:
        events.append(discovery_logs.notifications()[0])
    # A new connection error changes an Unknown server description, even
    # though the role is still Unknown. Direct mode keeps topology Single.
    role = "Unknown" if failed else "Standalone"
    events.extend([event("server_changed", previous_description="Unknown", new_description=role),
                   topology("Single", "Single")])
    return events


def observed(call, rule, events, **kwargs):
    request = {**call.request, "observeApm": True, "observeDiscovery": True, **kwargs}
    fields = {**call.expect.fields, "discovery": events, "callbacks": []}
    return replace(call, rules=tuple(dict.fromkeys((*call.rules, rule))), request=request, expect=replace(call.expect, fields=fields))


def history(write, failed):
    require(type(write) is bool and type(failed) is bool, "one direct selection")
    calls = [stable_client.configure({"version": "1"})]
    for api in (apm.NEW, *HOOKS, apm.INSTALL, apm.FREE):
        step = replace(apm.registration(api), rules=(TABLE,))
        calls.append(observed(step, TABLE, []) if api in (apm.INSTALL, apm.FREE) else step)
    select, get_id, release = descriptions.select_id(write=write)
    if failed:
        outcome = Contains({"success": False, "selectionError": True, "closedHello": True, "events": []},
                           ("reply", "value"))
        select = replace(select, rules=(), expect=outcome)
        calls.append(observed(select, ERROR, opening(True), closeHello=True))
    else:
        calls.append(observed(select, FIRST, opening(False)))
        for step in (get_id, release):
            calls.append(observed(step, FIRST, []))
    close = Call((), None, {"api": "mongoc_client_destroy"},
                 Contains({"success": True, "events": []}, ("error",)))
    events = [event("server_closed"), topology("Single", "Unknown"), event("topology_closed")]
    calls.append(observed(close, CLOSE, events))
    name = "driver-discovery-" + ("write" if write else "read") + ("-interrupted" if failed else "")
    return ClientHistory(name, tuple(calls))


def histories():
    return [history(write, lost) for write in (False, True) for lost in (False, True)]
