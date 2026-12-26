"""Diagnose later C calls only after an independently specified condition holds."""

from dataclasses import dataclass, replace
from functools import cache

import contract
from contract_export import canonical, term
from mongo80 import client_metadata, grid_partial, grid_streams, socket_calls, uri_parser, uri_release
from mongo80 import retry_clocks
from mongo80 import description_times
from mongo80.terms import Contains, Violation, check, same_pattern


@dataclass(frozen=True)
class Condition:
    plan: bytes
    name: str
    expect: Contains
    missing_uri: bool


DESCRIPTIONS = ("driver-library-discovery-", "driver-library-availability-", description_times.PREFIX)


def description_difference(original, release):
    """An owned snapshot, identical calls and one differing response predicate."""
    if not (original.name.startswith(DESCRIPTIONS)
            and release.name == original.name + "_261"
            and same_pattern(replace(original, name=release.name, steps=release.steps), release)):
        raise ValueError("different topology programs")
    changes = [i for i, (s, t) in enumerate(zip(original.steps, release.steps, strict=True), 1)
               if not same_pattern(s, t)]
    n, = changes
    left, right = original.steps[n - 1], release.steps[n - 1]
    if original.name.startswith(description_times.PREFIX):
        disputed = left.rules in ((description_times.DISCONNECT,), (description_times.NEGATIVE,)) and (
            right.rules == (left.rules[0] + "_261",) and "rttFixture" in right.request)
    else:
        disputed = right.rules in (("client.sdam_diagnostic_261",), ("client.sdam_version_261",),
                                   ("client.sdam_incompatible",))
    if not (1 < n < len(original.steps) and disputed
            and same_pattern(replace(left, rules=right.rules, expect=right.expect), right)
            and not same_pattern(left.expect, right.expect)
            and all(s.request["api"] in ("mongoc_cleanup", "mongoc_topology_description_destroy")
                    for s in original.steps[n:])):
        raise ValueError("topology continuation requires identical inputs followed only by disposal")
    return n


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
    # Identical calls, with only the post-fork process bytes disputed.
    # Context destruction in the parent requires no generated identifier.
    ids = {p.name: p for p in local[contract.bson_time.SUITE]}
    base, release = ids["bson-objectid-cached"], ids["bson-objectid-cached_261"]
    original, alternate = base.steps[1], release.steps[1]
    if (len(base.steps) != 3 or base.steps[2].request != {"api": "bson_context_destroy"}
            or not same_pattern(replace(base, name=release.name,
                                        steps=(base.steps[0], alternate, base.steps[2])), release)
            or not same_pattern(replace(original, rules=alternate.rules, expect=alternate.expect), alternate)
            or same_pattern(original.expect, alternate.expect)):
        raise ValueError("ObjectId continuation requires the same fork and disposal")
    register(base, 2, release.name, alternate.expect)
    descriptions = {p.name: p for p in local[contract.library.SUITE]}
    for name, release in descriptions.items():
        if name.startswith(DESCRIPTIONS) and name.endswith("_261"):
            base = descriptions[name.removesuffix("_261")]
            n = description_difference(base, release)
            register(base, n, release.name, release.steps[n - 1].expect)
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
    # For retry clocks the first call returns a usable result and the next
    # call checks whether the time on the earlier error was retained.
    for model, api in ((retry_clocks, retry_clocks.FIND),
                       (client_metadata, "mongoc_client_set_appname"),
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
