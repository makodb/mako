"""Explain strict v1 wire successes without an accepted visible C field."""

from dataclasses import dataclass
import json

import stable_fields as stable


@dataclass(frozen=True)
class Pair:
    command: str
    paths: tuple[str, ...]
    wire: tuple[str, int]
    client: tuple[str, int]
    kind: str


GREETING = "driver-api_stable_hello_observed"
METADATA = "api_stable_hello_metadata"
PAIRS = (
    Pair("aggregate", ("exchange", "exchange.boundaries", "exchange.bufferSize", "exchange.consumerIds",
                       "exchange.consumers", "exchange.key", "exchange.orderPreserving", "exchange.policy"),
         ("api_stable_exchange_extended", 3), ("driver-api_stable_exchange_range_buffered", 3), "internal producer"),
    Pair("authenticate", ("mechanism", "user"), ("x509_strict_named", 2), ("driver-x509_strict_named", 3),
         "redacted login"),
    Pair("hello", ("client",), (METADATA, 1), (GREETING, 9), "repeated metadata"),
    Pair("hello", ("internalClient", "internalClient.maxWireVersion", "internalClient.minWireVersion"),
         ("api_stable_hello_internalClient", 1), (GREETING, 10), "external greeting"),
    Pair("hello", ("speculativeAuthenticate",), (METADATA, 5), (GREETING, 11), "redacted marker"),
    Pair("*", ("lsid.txnNumber", "lsid.txnUUID", "lsid.uid"),
         ("txn_stable_router_pair_commit", 4), ("driver-txn_stable_router_local_1", 14), "parent session"),
)


def ensure(ok, what):
    if not ok:
        raise ValueError("strict C field comparison: " + what)


def schedule(fields, sites, names, missed):
    """Derive the entire planned difference. Never explain away a failed C success."""
    marked = set()
    positions = {(s["history"], s["step"]): s for s in sites}
    wire, client = set(), set()
    for s in sites:
        target = wire if s["mode"] in ("inline", "sequence") else client
        target.update(s["fields"])

    def point(key):
        name, n = key
        ensure(name in names, "unregistered witness")
        return {"history": name, "step": n, "passed": key not in missed}

    result = []
    for pair in PAIRS:
        group = [i for i, f in enumerate(fields) if f["command"] == pair.command and f["path"] in pair.paths]
        ensure(len(group) == len(pair.paths) and not marked.intersection(group), "missing or duplicated declaration")
        marked.update(group)
        witness = positions.get(pair.wire)
        command = "commitTransaction" if pair.command == "*" else pair.command
        ensure(witness and witness["command"] == command and witness["mode"] == "inline"
               and set(group) <= set(witness["fields"]), "wrong wire success")
        if pair.kind in ("parent session", "external greeting"):
            other = positions.get(pair.client)
            expected = "routed" if pair.kind == "parent session" else "client"
            ensure(other and other["command"] == command and other["mode"] == expected, "missing visible control")
        else:
            ensure(pair.client not in positions, "redaction or rejection counted as acceptance")
        result.append({"kind": pair.kind, "fields": group, "wire": point(pair.wire), "client": point(pair.client)})
    ensure(marked == wire - client, "unexplained difference between wire and C plans")
    return result


def reconcile(recorded, fields, sites, names, missed):
    expected = schedule(fields, sites, names, missed)
    ensure(json.dumps(recorded, sort_keys=True) == json.dumps(expected, sort_keys=True), "changed attribution")
    return expected


def validate(programs, rows, sites, missed):
    from mongo80.terms import Bind, Contains, OneOf, Ref, same_pattern
    fields, _ = stable.inventory(rows)
    evidence = schedule(fields, sites, set(programs), missed)
    for pair in PAIRS:
        wire = programs[pair.wire[0]][1].steps[pair.wire[1] - 1]
        plan = programs[pair.client[0]][1]
        call = plan.steps[pair.client[1] - 1]
        ensure(same_pattern(plan.steps[0].request, {"api": "mongoc_client_set_server_api",
                                                   "serverApi": {"version": "1", "strict": True}}),
               "missing initial strict configuration")
        ensure(wire.command == call.command, "different commands")
        outcome = call.expect.fields
        event, = outcome["events"]
        ensure(event["name"] == wire.command, "different started event")
        body = event["command"]
        if pair.kind == "parent session":
            ensure(type(body) is Contains and type(body.fields.get("lsid")) is dict
                   and set(body.fields["lsid"]) == {"id"}, "unconstrained driver session")
            continue
        if pair.kind == "external greeting":
            ensure(type(body) is Contains and {"client", "internalClient", "speculativeAuthenticate"}
                   <= set(body.absent), "internal fields not excluded")
            continue
        desired = {k: v for k, v in wire.request.items() if k not in ("$db", "apiVersion", "apiStrict")}
        ensure(same_pattern(call.request["command"], desired), "different application input")
        if pair.kind.startswith("redacted"):
            ensure(body == {} and outcome["success"] is True and stable.positive(call.command, outcome["reply"]),
                   "redacted event without a positive reply")
            continue
        ensure(outcome["success"] is False and type(body) is Contains
               and same_pattern(body.fields, {k: v for k, v in wire.request.items() if k != "$db"}),
               "different strict event or failure")
        code = outcome["reply"].fields["code"]
        error = outcome["error"].fields["code"]
        if pair.kind == "internal producer":
            ensure(type(code) is Bind and code.kind == OneOf((2, 323)) and error == Ref(code.name),
                   "unbound exchange error")
        else:
            ensure(code == error == 186, "wrong metadata error")
    return evidence
