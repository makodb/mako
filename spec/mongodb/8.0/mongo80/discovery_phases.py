"""Finite SDAM traces. Replay each published prefix against a fresh, unopened client."""

from dataclasses import replace

from . import library
from .driver_runtime import call
from .terms import Bag, Bind, Contains, Kind, Long, ObjectId, Ref, TextIncludes, require

TYPES = ("Unknown", "Single", "ReplicaSetWithPrimary", "ReplicaSetNoPrimary", "Sharded", "LoadBalanced")
ROLES = ("Unknown", "Standalone", "Mongos", "PossiblePrimary", "RSPrimary", "RSSecondary", "RSArbiter",
         "RSOther", "RSGhost", "LoadBalancer")
EVENTS = ("topology_opening_event", "server_opening_event", "server_closed_event",
          "server_description_changed_event", "topology_description_changed_event")


def bson(item):
    """Only the two extended JSON leaf types used by the topology fixtures."""
    if type(item) is list:
        return [bson(x) for x in item]
    if type(item) is dict:
        if set(item) == {"$oid"}:
            return ObjectId(bytes.fromhex(item["$oid"]))
        if set(item) == {"$numberLong"}:
            return Long(int(item["$numberLong"]))
        require(all(not key.startswith("$") for key in item), "unrecognized discovery BSON")
        return {key: bson(value) for key, value in item.items()}
    return item


def inputs(phase):
    require(set(phase) <= {"description", "responses", "applicationErrors", "outcome"}, "SDAM phase")
    replies = [{"from": address, "hello": bson(doc)} for address, doc in phase.get("responses", [])]
    errors = []
    for error in phase.get("applicationErrors", []):
        require({"address", "maxWireVersion", "type", "when"} <= set(error)
                <= {"address", "type", "when", "maxWireVersion", "generation", "response"}
                and (error["type"] == "command") == ("response" in error)
                and error["type"] in ("command", "network", "timeout")
                and error["when"] in ("beforeHandshakeCompletes", "afterHandshakeCompletes"),
                "application error phase")
        errors.append(bson(error))
    return {"replies": replies, "errors": errors}


def description(fields):
    require(fields["type"] in ROLES and set(fields) <= {
        "type", "setName", "setVersion", "electionId", "topologyVersion", "pool", "logicalSessionTimeoutMinutes",
        "minWireVersion", "maxWireVersion", "error"}, "published server description fields")
    result = bson(fields)
    if "error" in fields:
        result["error"] = TextIncludes((fields["error"],))
    for key in ("setVersion", "logicalSessionTimeoutMinutes"):
        if result.get(key) is not None:
            result[key] = Long(result[key])
    return Contains(result)


def topology(outcome):
    kind = outcome["topologyType"]
    require(kind in TYPES and set(outcome) <= {"servers", "topologyType", "setName", "logicalSessionTimeoutMinutes",
                                              "maxSetVersion", "maxElectionId", "compatible"}, "topology fields")
    roles = [s["type"] for s in outcome["servers"].values()]
    if kind.startswith("ReplicaSet"):
        require(roles.count("RSPrimary") == int(kind == "ReplicaSetWithPrimary"), "published primary count")
    if kind == "Sharded":
        require(set(roles) <= {"Unknown", "Mongos"}, "router roles")
    view = {k: bson(v) for k, v in outcome.items() if k not in ("servers", "topologyType")}
    for key in ("maxSetVersion", "logicalSessionTimeoutMinutes"):
        if view.get(key) is not None:
            view[key] = Long(view[key])
    # The address set is closed, although each description may contain unspecified fields.
    view["servers"] = {address: description(s) for address, s in outcome["servers"].items()}
    return Contains(view)


def event_sequence(outcome):
    require(set(outcome) == {"events"}, "monitor phase")
    result = []
    for event in outcome["events"]:
        (name, doc), = event.items()
        require(name in EVENTS and doc["topologyId"] == "42", "SDAM event identity")
        identity = Ref("monitored", Kind.OBJECT_ID) if result else Bind("monitored", Kind.OBJECT_ID)
        fields = {**doc, "topologyId": identity}
        if name == "topology_description_changed_event":
            for label in ("previousDescription", "newDescription"):
                fields[label] = {**doc[label], "servers": Bag(doc[label]["servers"])}
        result.append({name: fields})
    return result


def category(row, phase):
    group = row["group"]
    if group == "errors":
        if "applicationErrors" in phase:
            first, = phase["applicationErrors"]
            return first["type"]
        return "error_hello"
    if group == "rs":
        servers = phase["outcome"]["servers"]
        if any(not doc and servers[address].get("topologyVersion", False) is None
               for address, doc in phase.get("responses", [])):
            return "disconnect"
        if any("error" in s for s in servers.values()):
            return "stale_primary"
        if any(k in phase["outcome"] for k in ("maxSetVersion", "maxElectionId")):
            return "election"
    return group.replace("-", "_")


def programs(row):
    schedule = []
    for n, phase in enumerate(row["phases"], 1):
        schedule.append(inputs(phase))
        fixture = {"uri": row["uri"], "phases": list(schedule)}
        rule = "client.sdam_" + category(row, phase)
        outcome = phase["outcome"]
        if row["group"] == "monitoring":
            step = call("client_set_apm_callbacks", rule, True, discoveryFixture=fixture)
            extra = {"changes": event_sequence(outcome)}
        else:
            step = call("topology_description_type", rule, outcome["topologyType"], discoveryFixture=fixture)
            extra = {"description": topology(outcome)}
        expect = replace(step.expect, fields={**step.expect.fields, **extra})
        yield library.program(f"discovery-{row['name']}-{n}", replace(step, expect=expect))


def histories(rows):
    return [p for row in rows if row.get("skip") is False for p in programs(row)]
