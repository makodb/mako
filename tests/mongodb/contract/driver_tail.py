"""Diagnose later C calls only after an independently specified condition holds."""

from dataclasses import dataclass, replace
from functools import cache

import contract
from contract_export import canonical, term
from mongo80 import client_metadata, grid_partial, grid_streams, socket_calls, uri_parser, uri_release
from mongo80.terms import Contains, Violation, check


@dataclass(frozen=True)
class Condition:
    plan: bytes
    name: str
    expect: Contains
    missing_uri: bool


@cache
def conditions():
    """Register the reviewed public calls and their precompiled release counterparts."""
    result = {}

    def register(plan, n, name, expect, *, missing=False):
        key = (plan.name, n)
        if key in result or not 1 <= n < len(plan.steps):
            raise ValueError("invalid private continuation position")
        result[key] = Condition(canonical(term(plan)), name, expect, missing)

    # Each accepted public fixture requires a handle. When the release
    # rejects it, the adapter has no object on which to run the getters.
    local = contract.local_cases()
    published = {(p.source, p.index): p for p in local[uri_parser.SUITE]}
    for release in local[uri_release.SUITE]:
        plan = published.get((release.source, release.index))
        if plan is None or len(plan.steps) == 1:
            continue
        parse = release.steps[0]
        if term(parse.request) != term(plan.steps[0].request):
            raise ValueError("different URI parse requests")
        expected = parse.expect.fields
        if expected["success"] is False:
            register(plan, 1, release.name, parse.expect, missing=True)
        elif expected.get("warned") is False and plan.steps[0].expect.fields.get("warned") is True:
            register(plan, 1, release.name, parse.expect)

    # The accepted late name only affects future handshakes. The next
    # ping must reuse the connection. The file and bucket are still
    # owned after a stream status or a short destination write.
    for model, api in ((client_metadata, "mongoc_client_set_appname"),
                       (grid_partial, "mongoc_gridfs_bucket_download_to_stream"),
                       (grid_streams, "mongoc_stream_flush"), (grid_streams, "mongoc_stream_close")):
        cases = {case.name: case for case in model.CASES}
        for case in cases.values():
            if not case.release:
                continue
            original = cases[case.name.removesuffix("_261")]
            plan, replies = original.compile()
            release, other = case.compile()
            for n, (step, alternate) in enumerate(zip(plan.steps, release.steps, strict=True), 1):
                if step.request["api"] != api or term(step.expect) == term(alternate.expect):
                    continue
                if (term(replies) != term(other)
                        or term([s.request for s in plan.steps]) != term([s.request for s in release.steps])
                        or any(term(a.expect) != term(b.expect)
                               for a, b in zip(plan.steps[n:], release.steps[n:], strict=True))):
                    raise ValueError("private continuation requires the same requests, replies and suffix")
                register(plan, n, release.name, alternate.expect)

    # Interruption never satisfies the deadline. The listener is an
    # independent handle and still needs destruction after a null accept.
    plan = socket_calls.deadline("ms")
    expect = plan.steps[-2].expect
    expired = replace(expect, fields={**expect.fields, "guardExpired": True})
    register(plan, len(plan.steps) - 1, "interruptedAccept", expired)
    return result


def condition(plan, n):
    guard = conditions().get((plan.name, n))
    if guard is not None and guard.plan == canonical(term(plan)):
        return guard
    return None


def position(n, step):
    return {"step": n, "api": step.request["api"], "rules": list(step.rules)}


def diagnose(plan, n, values, bindings):
    """Use the same observation and a copy of bindings. Never clear the failure."""
    guard = condition(plan, n)
    if guard is None or len(values) != len(plan.steps):
        return None
    pending = dict(bindings)
    try:
        check(guard.expect, values[n - 1], pending)
        if guard.missing_uri:
            for value in values[n:]:
                check({"warned": False, "success": False, "events": []}, value, {})
    except Violation:
        return None
    result = {"condition": guard.name}
    if not guard.missing_uri:
        for i, (step, value) in enumerate(zip(plan.steps[n:], values[n:], strict=True), n + 1):
            try:
                check(step.expect, value, pending)
            except Violation:
                result["mismatch"] = position(i, step)
                break
    return result
