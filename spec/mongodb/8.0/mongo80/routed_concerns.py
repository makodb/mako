"""Router effects for explicit majority and undefined write concerns.

Each row in the published sharded command table supplies a distinct
operation shape, routing choice and output policy. Use private integer
ranges and exact small sums to make every surviving document checkable.
"""

from copy import deepcopy
from dataclasses import replace

from . import concern_options as wc
from . import map_reduce, named_concerns, owners, partitions, placement, replica, routing
from .model import Model
from .output import Output
from .terms import ShardErrorMessages, SourceReview
from .terms import Contains, IfPresent, Number, OneOf, ShardResult, ShardResults, Step, fail, ok, require

SUITE = "routed-concerns"
LOCAL = ("createIndexes", "update", "change", "pipeline")
DISTRIBUTED = ("indexes", "insert")
OUTPUTS = ("out_local", "out_target", "out_all", "map_local", "merge_local",
           "map_all", "merge_all", "map_local_cross", "map_all_cross", "merge_local_cross", "merge_all_cross")
CASES = ("indexes", "createIndexes", "insert", "rename", "update", "change", "pipeline", *OUTPUTS)


def placement_steps(db, *, split=False):
    require(db.startswith("catalog_"), "private concern database")
    yield routing.admin("owners.assign", {"enableSharding": db, "primaryShard": routing.SHARD}, ok())
    yield owners.primary_row(db, routing.SHARD)
    if split:
        yield routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())


def distribute(m, identity):
    """Move [0,20) to the second owner. Keep both outer chunks with the primary."""
    require(m.state.catalog.exists and m.state.data and identity in ("modeInput", "modeOutput"),
            "existing populated collection")
    ns = m.database + "." + m.collection
    chunks = partitions.Intervals(routing.SHARD)
    m.steps.append(routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    partitions.catalog(m, chunks, initial=True, identity=identity)
    for cut in (0, 20):
        chunks.split(cut)
        m.steps.append(routing.admin("rmode.split", {"split": ns, "middle": {"_id": cut}}, ok()))
    selector, moved = chunks.move(owners.SHARD, bounds=(0, 20))
    require(moved, "second owner")
    command = {"moveChunk": ns, "to": owners.SHARD, **selector, "_waitForDelete": True}
    m.steps.append(routing.admin("partition.move", command, ok()))
    partitions.catalog(m, chunks, identity=identity)
    partitions.resident(m, chunks)
    return chunks


def index_reply(split, missing):
    addresses = (replica.MEMBER, owners.HOST) if split else (replica.MEMBER,)
    fields = {"createdCollectionAutomatically": IfPresent(False),
              "numIndexesBefore": IfPresent(Number(1, True)), "numIndexesAfter": IfPresent(Number(2, True))}
    result = ok(**fields)
    if missing:
        # The enclosing command must report the concern error. Individual
        # shard subdocuments can retain that same error.
        error = named_concerns.unknown(result, "invalid").fields["writeConcernError"]
        result = Contains({**result.fields, "writeConcernError": IfPresent(error)}, ("writeErrors",))
    return ok(raw=ShardResults(tuple(ShardResult(member, result) for member in addresses)))


def batch_error(result, split):
    """The router may omit the member's errInfo, but any retained settings must agree."""
    single = named_concerns.unknown(result, "invalid")
    problem = single.fields["writeConcernError"]
    effective = problem.fields["errInfo"].fields["writeConcern"]
    fields = dict(problem.fields)
    if split:
        fields.update(code=Number(64, True), codeName="WriteConcernFailed",
                      errmsg=ShardErrorMessages((routing.SHARD, owners.SHARD), 79, "UnknownReplWriteConcern"))
    full = Contains({**single.fields, "writeConcernError": Contains(fields)}, single.absent)
    optional = IfPresent(Contains({"writeConcern": IfPresent(effective)}, ("wtimeout",)))
    problem = Contains({**fields, "errInfo": optional})
    expected = Contains({**single.fields, "writeConcernError": problem}, single.absent)
    return expected, SourceReview("rmode.details", full)


def write(step, missing, *, split=False):
    require(step.command in ("createIndexes", "findAndModify", "insert", "update", "renameCollection"),
            "router concern operation")
    result = index_reply(split, missing) if step.command == "createIndexes" else step.expect
    review = None
    if step.command == "renameCollection":
        rule = "rmode.rename"
    elif step.command in ("insert", "update") and missing:
        rule = "rmode.batch"
        result, review = batch_error(result, split)
    else:
        rule = "rmode.dispatched"
        if missing:
            result = named_concerns.unknown(result, "invalid")
    return replace(step, rules=(*routing.WIRE, rule), expect=result, review=review,
                   request=wc.add(step.request, named_concerns.MISSING if missing else wc.MAJORITY))


def ordinary(case, label, missing):
    plan, index, _ = wc.fixture(case, label)
    db = plan.steps[0].request["$db"]
    change = write(plan.steps[index], missing)
    steps = (*placement_steps(db), *plan.steps[:index], change, *plan.steps[index + 1:])
    return replace(plan, steps=steps, profile=replica.SHARDS)


def rename(label, missing):
    m = Model(label, "leaves", "catalog_" + label)
    m.steps.extend(placement_steps(m.database))
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "type": "oak"}]})
    m.issue({"find": m.collection})
    old = "leaves"
    target = "needles"
    m.steps.append(Step((*routing.WIRE, "rmode.namespace"), {"find": target, "$db": m.database},
                        placement.cursor([], m.database + "." + target)))
    m.issue({"renameCollection": m.database + "." + old, "to": m.database + "." + target})
    m.steps[-1] = write(m.steps[-1], missing)
    m.steps.append(Step((*routing.WIRE, "rmode.namespace"), {"find": old, "$db": m.database},
                        placement.cursor([], m.database + "." + old)))
    m.issue({"find": m.collection})
    m.issue({"listIndexes": m.collection})
    return replace(m.finish(), profile=replica.SHARDS)


def distributed(case, label, missing):
    m = Model(label, "leaves", "catalog_" + label)
    m.steps.extend(placement_steps(m.database, split=True))
    m.issue({"insert": m.collection, "documents": [{"_id": -3, "type": "oak"}, {"_id": 3, "type": "maple"}]})
    chunks = distribute(m, "modeInput")
    if case == "indexes":
        m.issue({"listIndexes": m.collection})
        m.issue({"createIndexes": m.collection, "indexes": [{"key": {"type": 1}, "name": "by_type"}]})
    else:
        require(case == "insert", "multi-owner batch")
        m.issue({"insert": m.collection, "documents": [{"_id": -1, "type": "ash"}, {"_id": 0, "type": "elm"}]})
    m.steps[-1] = write(m.steps[-1], missing, split=True)
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    partitions.resident(m, chunks)
    if case == "indexes":
        m.issue({"listIndexes": m.collection})
        listing = m.steps[-1]
        rules = (*routing.WIRE, "rmode.indexes")
        m.steps.append(replace(listing, rules=rules, on_member=True))
        m.steps.append(owners.DataStep(rules, listing.request, listing.expect))
    return replace(m.finish(), profile=replica.SHARDS)


def error():
    def command_error(code, name):
        reply = fail(code)
        return Contains({**reply.fields, "codeName": name}, ("writeConcernError", "writeErrors", "cursor", "result"))

    return OneOf((command_error(64, "WriteConcernFailed"), command_error(79, "UnknownReplWriteConcern")))


def separate(o, collection, identity):
    start = len(collection.steps)
    chunks = distribute(collection, identity)
    o.steps.extend(collection.steps[start:])
    return chunks


def output(case, label, missing):
    """Model destination publication independently of the command's error envelope."""
    cross = case.endswith("_cross")
    merge = case.startswith("merge_")
    aggregate = case.startswith("out_")
    split = "_all" in case or case == "out_target"
    o = Output(label, cross_database=cross)
    src, dst = o.source, o.destination
    o.steps.extend(placement_steps(src.database, split=split or merge))
    if cross:
        o.steps.extend(placement_steps(dst.database))
    rows = [dict(doc, _id=i) for doc, i in zip(map_reduce.input_rows(), (-7, 1, 3, -3, 23), strict=True)]
    o.insert(src, rows)
    if split:
        separate(o, src, "modeInput")
    if merge:
        # All emitted keys are in [0,20). The sentinel on the other
        # owner is outside the output and must remain unchanged.
        o.insert(dst, [{"_id": -1, "value": 40}])
        target = separate(o, dst, "modeOutput")
    o.read(src)
    o.read(dst)
    initial = deepcopy(dst.state)
    if aggregate:
        stages = [{"$match": {"_id": -3}}] if case == "out_target" else [{"$sort": {"_id": 1}}]
        o.run([*stages, {"$out": dst.collection}])
    else:
        spec = {"merge" if merge else "replace": dst.collection}
        if cross:
            spec["db"] = dst.database
        map_reduce.run(o, spec if merge or cross else dst.collection)
    command = o.steps[-1]
    request = wc.add(command.request, named_concerns.MISSING if missing else wc.MAJORITY)
    if merge:
        require(all(target.owner(key) == owners.SHARD for key in dst.state.data if key >= 0),
                "all emitted keys on one owner")
        request["out"] = {**request["out"], "sharded": True}
    if missing:
        if not merge:
            dst.state = initial
        rule = "rmode.merge" if merge else "rmode.replace"
        o.steps[-1] = Step((*routing.WIRE, rule), request, error())
    else:
        o.steps[-1] = replace(command, rules=(*command.rules, "rmode.publish"), request=request)
    if aggregate:
        o.read(dst)
        o.read(src)
    else:
        map_reduce.observe(o)
    if merge:
        for key, row in dst.state.data.items():
            require(key == row["_id"], "exact output identity")
            dst.state.data[key] = map_reduce.document(key, row["value"])
        start = len(dst.steps)
        partitions.resident(dst, target)
        o.steps.extend(dst.steps[start:])
    return o.finish(replica.SHARDS)


def history(case, missing):
    require(case in CASES and type(missing) is bool, "published router mode case")
    label = "rmode_" + ("missing_" if missing else "valid_") + case
    if case in LOCAL:
        return ordinary(case, label, missing)
    if case == "rename":
        return rename(label, missing)
    if case in DISTRIBUTED:
        return distributed(case, label, missing)
    return output(case, label, missing)


def histories():
    for case in CASES:
        for missing in (False, True):
            yield history(case, missing)
