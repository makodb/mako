"""Membership, bounds and ownership controls with one private shard."""

from dataclasses import replace

from . import hash_values, placement, range_cases, ranges, shard_fields
from .client import Call, ComparedCall
from .operator_trials import failure, simple_command
from .option_pairs import monitored, rejection
from .routing import SHARD, WIRE, admin
from .terms import Bind, BsonLimit, CommandErrorCode, Contains, IfPresent, Kind, Number, Ref
from .terms import SourceReview, Step, ok, require


SUITE = "range-option-types"
SCOPE = {"addShardToZone": ("zone",), "updateZoneKeyRange": ("min", "max", "zone"),
         "split": ("middle", "find", "bounds"), "mergeAllChunksOnShard": ("shard", "maxNumberOfChunksToMerge"),
         "clearJumboFlag": ("find", "bounds")}
LOW, HIGH = {"code": BsonLimit.MIN_KEY}, {"code": BsonLimit.MAX_KEY}
FULL = [LOW, HIGH]


def malformed(control, path):
    require(path in SCOPE[control.command], "one interval or membership option")
    if control.command != "split":
        return rejection(WIRE, control.request, path, "option.range_type")
    return selector_failure(control, path)


def selector_failure(control, path):
    family = {"split": "split", "mergeChunks": "merge"}[control.command]
    bad = rejection(WIRE, control.request, path, f"option.{family}_type")
    complete = Contains({**bad.expect.fields, "codeName": Kind.NONEMPTY})
    reject = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY, "code": IfPresent(Kind.NONNEGATIVE_INT32)})
    return replace(bad, expect=reject, review=SourceReview(f"option.{family}_envelope", complete))


def zone_rows(p):
    command = {"find": "tags", "filter": {"ns": p.ns}, "sort": {"min": 1},
               "projection": {"_id": 0, "ns": 1, "min": 1, "max": 1, "tag": 1}, "$db": "config"}
    rows = [{"ns": p.ns, "min": ranges.point(lo), "max": ranges.point(hi), "tag": zone}
            for (lo, hi), zone in sorted(p.ranges.items())]
    return Step((*WIRE, "option.zone_rows"), command, placement.cursor(rows, "config.tags"))


def zones(label):
    p = ranges.Zones(label)
    p.insert((1, -1), (2, 0), (3, 9), (4, 10))
    steps = p.m.steps
    p.listing()
    before = steps[-1]
    p.add("East")
    steps[-2:-2] = [malformed(steps[-2], "zone"), before]
    empty = zone_rows(p)
    p.update(0, 10, "East")
    command = steps.pop()
    for path in SCOPE["updateZoneKeyRange"]:
        steps.extend((malformed(command, path), empty))
    present = zone_rows(p)
    steps.extend((command, present))
    for low, high, code in ((-10, 20, 178), (10, 0, 9), (11, 10, 9), (0, -1, 9)):
        request = {**command.request, "min": ranges.point(low), "max": ranges.point(high)}
        steps.extend((Step((*WIRE, "option.zone_conflict"), request, failure(code)), present))
    p.update(0, 10, None)
    steps.append(zone_rows(p))
    p.remove("East")
    return range_cases.finish(p)


def partition(*cuts):
    query = {"find": "chunks", "filter": {"uuid": shard_fields.CURRENT}, "sort": {"min": 1},
             "projection": {"_id": 0, "min": 1, "max": 1, "shard": 1, "jumbo": 1}, "$db": "config"}
    edges = [LOW, *({"code": n} for n in cuts), HIGH]
    docs = [{"min": a, "max": b, "shard": SHARD, "jumbo": IfPresent(False)}
            for a, b in zip(edges, edges[1:])]
    return Step((*WIRE, "option.partition"), query, placement.cursor(docs, "config.chunks"))


def split(label, selector):
    if selector == "bounds":
        p = placement.Placement(label)
        p.m.steps.append(admin("chunk.quiesce", {"balancerStop": 1}, ok()))
        p.shard(placement.HASH)
        shard_fields.identify(p)
        values = (0, -1, 1, 42, -(2**31))
        p.insert(*enumerate(values, 1))
        cut = sorted(hash_values.key(key) for key in values)[len(values) // 2]
        control = admin("chunk.hash_median", {"split": p.ns, "bounds": FULL}, ok())
        clear = admin("chunk.clear_full", {"clearJumboFlag": p.ns, "bounds": FULL}, ok())
    else:
        p = ranges.Chunks(label)
        shard_fields.identify(p)
        p.insert(*enumerate((-8, -5, 1, 3, 11), 1))
        if selector == "find":
            p.median(-5)
        else:
            require(selector == "middle", "one explicit or median cut")
            p.split(4)
        cut, = p.cuts
        control = p.m.steps.pop()
        clear = admin("option.clear_point", {"clearJumboFlag": p.ns, "find": ranges.point(3)}, ok())
    before, after = partition(), partition(cut)
    steps = p.m.steps
    if selector != "middle":
        steps.extend((malformed(clear, selector), before, clear, before))
    steps.extend((malformed(control, selector), before, control, after))
    steps.extend((admin("chunk.merge", {"mergeChunks": p.ns, "bounds": FULL}, ok()), before))
    return range_cases.finish(p)


def single(label):
    p = ranges.Chunks(label)
    shard_fields.identify(p)
    p.insert((1, 4))
    p.merge_all(maximum=3)
    steps = p.m.steps
    control = steps.pop()
    for path in SCOPE["mergeAllChunksOnShard"]:
        steps.extend((malformed(control, path), partition()))
    steps.extend((Step((*WIRE, "migration.shard_name"), {**control.request, "shard": ""}, failure(None)),
                  partition()))
    steps.extend((control, partition()))
    return range_cases.finish(p)


def join_chunks(step, ns):
    """A simple driver batch cannot pass a previous UUID as a command argument."""
    q = step.request
    require(q.get("find") == "chunks" and q["$db"] == "config", "private chunk lookup")
    uuid = q["filter"]["uuid"]
    where = {k: v for k, v in q["filter"].items() if k != "uuid"}
    pipeline = [{"$match": {"_id": ns}},
                {"$lookup": {"from": "chunks", "localField": "uuid", "foreignField": "uuid", "as": "parts"}},
                {"$unwind": "$parts"}, {"$replaceRoot": {"newRoot": "$parts"}}]
    if where:
        pipeline.append({"$match": where})
    if "sort" in q:
        pipeline.append({"$sort": q["sort"]})
    pipeline.append({"$project": {**q["projection"], "uuid": 1}})
    body = {"aggregate": "collections", "pipeline": pipeline, "cursor": {}, "$db": "config"}
    rows = step.expect.fields["cursor"].fields["firstBatch"]
    expected = placement.cursor([{**row, "uuid": uuid} for row in rows], "config.collections")
    return replace(step, request=body, expect=expected)


def error_call(step, profile):
    family = {"split": "split", "mergeChunks": "merge"}[step.command]
    require(step.review.rule == f"option.{family}_envelope", "independent error fields")
    handle = family + "Reply"
    request, event = simple_command(step, profile)
    issue = Contains({"domain": "server", "code": CommandErrorCode(Ref(handle)), "message": Kind.NONEMPTY})
    expected = Contains({"events": [event], "success": False,
                         "reply": Bind(handle, step.expect), "error": issue})
    call = Call(("client.monitor", f"client.{family}_type"), step.command, request, expected)
    return ComparedCall.alongside(call, f"client.{family}_envelope", Contains({"reply": step.review.expect}))


def client(plan, rule="client.range_option"):
    ns = next(s.request["shardCollection"] for s in plan.steps if s.command == "shardCollection")
    steps = [join_chunks(s, ns) if "option.partition" in s.rules else s for s in plan.steps]
    plain = replace(plan, steps=tuple(s for s in steps if not s.review))
    program = monitored(plain, rule)
    calls = iter(program.steps)
    full = tuple(error_call(s, plan.profile) if s.review else next(calls) for s in steps)
    return replace(program, steps=full)


def independent(plan, index):
    step = plan.steps[index - 1]
    if not step.request or step.command not in SCOPE:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def histories(*, driver):
    for kind in ("zones", "single", *SCOPE["split"]):
        name = "range_type_" + kind
        label = ("c_" if driver else "w_") + name
        plan = zones(label) if kind == "zones" else single(label) if kind == "single" else split(label, kind)
        plan = replace(plan, name=name)
        yield client(plan) if driver else plan
