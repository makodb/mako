"""Strict transaction identity and recovery on a private single-shard router."""

from dataclasses import replace

from . import api_continuations, api_strict_fields as api, child_sessions, routed_txn, stable, stable_client


SUITE = "stable-transaction-options"
PREFIX = "txn_stable_router_"
TOKEN = "api.stable_recovery"
CLIENT = "client.stable_recovery"


def wire(label, ext, action):
    # The original router model fixes both the token and the visible
    # final state. No observed body is used to derive the desired commit.
    plan = child_sessions.transaction(PREFIX + label, ext, action)
    start, *rest = plan.steps
    steps = tuple(api_continuations.tagged(s, stable.STRICT, TOKEN) for s in rest)
    return replace(plan, name=PREFIX + label + "_" + action, steps=(start, *steps))


def client(commit):
    plan = routed_txn.client(commit, strict=True)
    steps = [stable_client.configure(api.CONFIG)]
    for call in plan.steps:
        annotated = stable_client.annotate(call, api.CONFIG)
        if call.request.get("observeRouter"):
            annotated = replace(annotated, rules=(*annotated.rules, CLIENT))
        steps.append(annotated)
    return replace(plan, steps=tuple(steps))


def histories(*, driver):
    if driver:
        for commit in (True, False):
            yield client(commit)
    else:
        for label, ext in (("parent", {}), ("uuid", child_sessions.CHILD), ("pair", child_sessions.BOTH)):
            for action in ("commit", "abort"):
                yield wire(label, ext, action)


def independent(plan, index):
    # A missing body token or server pin prevents validating the
    # terminal command. Keep only the independent wire read and cleanup.
    return plan.name.startswith(PREFIX) and plan.steps[index - 1].command in (
        "commitTransaction", "abortTransaction", "find") and index < len(plan.steps)
