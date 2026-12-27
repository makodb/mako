"""Strict transaction identity and recovery on a private single-shard router."""

from dataclasses import replace

from . import api_continuations, api_strict_fields as api, child_sessions, routed_txn, stable, stable_client
from . import causal, routing
from .terms import Bind, Kind, Ref, TimeFloor, require


SUITE = "stable-transaction-options"
PREFIX = "txn_stable_router_"
TOKEN = "api.stable_recovery"
CLIENT = "client.stable_recovery"
DETAILS = "client.stable_routed_fields"
LEVELS = ("local", "majority", "snapshot")


def wire(label, ext, action):
    # The original router model fixes both the token and the visible
    # final state. No observed body is used to derive the desired commit.
    plan = child_sessions.transaction(PREFIX + label, ext, action)
    start, *rest = plan.steps
    steps = tuple(api_continuations.tagged(s, stable.STRICT, TOKEN) for s in rest)
    return replace(plan, name=PREFIX + label + "_" + action, steps=(start, *steps))


def detailed(call, previous):
    """Use a predetermined single-shard token on an independent set of C transactions."""
    fields = call.expect.fields
    event, = fields["events"]
    begin, end = fields["routerEvents"]
    cmd = event["command"]
    stamp = Bind("gossip_" + call.command, TimeFloor(previous) if previous else Kind.LOGICAL_TIME)
    body = {**cmd.fields, "$db": event["database"], "$clusterTime": causal.cluster(stamp)}
    token = {"recoveryShardId": routing.SHARD}
    if call.command in ("commitTransaction", "abortTransaction"):
        require(body["recoveryToken"].name == "lastRecovery", "terminal token")
        body["recoveryToken"] = token
    else:
        require("recoveryToken" in end.fields, "body token")
        end = replace(end, fields={**end.fields, "recoveryToken": token})
    full = {**event, "command": replace(cmd, fields=body)}
    reply = replace(call.expect, fields={**fields, "events": [full], "routerEvents": [begin, end]})
    return replace(call, rules=(*call.rules, DETAILS), expect=reply), Ref(stamp.name)


def client(commit, *, level=None, numbered=False):
    plan = routed_txn.client(commit, strict=True, level=level, numbered=numbered)
    steps = [stable_client.configure(api.CONFIG)]
    previous = None
    for call in plan.steps:
        annotated = stable_client.annotate(call, api.CONFIG)
        if call.request.get("observeRouter"):
            annotated = replace(annotated, rules=(*annotated.rules, CLIENT))
            if level is not None:
                annotated, previous = detailed(annotated, previous)
        steps.append(annotated)
    return replace(plan, steps=tuple(steps))


def histories(*, driver):
    if driver:
        for commit in (True, False):
            yield client(commit)
            for level in LEVELS:
                yield client(commit, level=level)
                yield client(commit, level=level, numbered=True)
    else:
        for label, ext in (("parent", {}), ("uuid", child_sessions.CHILD), ("pair", child_sessions.BOTH)):
            for action in ("commit", "abort"):
                yield wire(label, ext, action)


def independent(plan, index):
    # A missing body token or server pin prevents validating the
    # terminal command. Keep only the independent wire read and cleanup.
    return plan.name.startswith(PREFIX) and plan.steps[index - 1].command in (
        "commitTransaction", "abortTransaction", "find") and index < len(plan.steps)
