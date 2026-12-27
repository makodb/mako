"""Write concern is validated before applying a standalone write.

Use the modeled accepted operation for the transition. Insert failed
attempts while the original state is still visible, inspect it after each
failure, then check the accepted operation and the resulting state.
"""

from dataclasses import replace

from . import map_reduce, oplog, oplog_replay, owners, refinement, replica, routing
from .model import Model
from .output import Output
from .placement import cursor
from .terms import Contains, History, Kind, Number, OrderedDocument, Step, fail, ok, require

SUITE = "write-concern-options"
WIRE = routing.WIRE
JOURNALED = {"w": 1, "j": True}
INVALID = ({"w": "invalid"}, {"w": 2}, {"j": "invalid"})
ACTIONS = ("insert", "createIndexes", "update", "change", "pipeline", "remove", "applyOps", "aggregate", "mapReduce")


def add(request, concern):
    require("writeConcern" not in request and type(concern) is dict and "$db" in request,
            "a fresh top-level write concern")
    return {**{k: v for k, v in request.items() if k != "$db"}, "writeConcern": dict(concern), "$db": request["$db"]}


def unsupported(request, concern, rule):
    error = replace(fail(72), absent=("writeConcernError", "writeErrors"))
    return Step((*WIRE, rule), add(request, concern), error)


def read_only(command):
    if command == "mapReduce":
        o = map_reduce.example("concern_inline")
        map_reduce.run(o, map_reduce.INLINE)
        index = len(o.steps) - 1
        o.read(o.source)
        plan = o.finish()
    else:
        m = Model("wc_read_" + command, "items", "catalog_wc_read_" + command)
        m.issue({"insert": m.collection, "documents": [{"_id": 1, "type": "oak"}]})
        options = {"find": {"filter": {"_id": 1}}, "count": {"query": {"type": "oak"}},
                   "distinct": {"key": "_id"}}
        index = len(m.steps)
        m.issue({command: m.collection, **options[command]})
        m.issue({"find": m.collection, "sort": {"_id": 1}})
        plan = m.finish()
    original = plan.steps[index]
    rejected = tuple(unsupported(original.request, wc, "wc.read_only") for wc in INVALID[:1] + ({"w": 1},))
    return replace(plan, steps=(*plan.steps[:index], *rejected, *plan.steps[index:]))


def router():
    db, c = "catalog_wc_router", "items"
    ping = {"ping": 1, "$db": db}
    docs = [{"_id": 1}, {"_id": 2}]
    steps = [unsupported(ping, wc, "wc.router") for wc in ({"w": 1}, {})]
    steps.append(Step((*WIRE, "wc.router"), ping, ok()))
    for action in ("insert", "delete"):
        for doc, wc in zip(docs, ({"w": 1}, {}), strict=True):
            args = {"documents": [doc]} if action == "insert" else {"deletes": [{"q": doc, "limit": 1}]}
            req = {action: c, **args, "$db": db}
            steps.append(Step((*WIRE, "wc.router"), add(req, wc), ok(n=Number(1, True))))
        rows = docs if action == "insert" else []
        query = {"find": c, "sort": {"_id": 1}, "$db": db}
        steps.append(Step((*WIRE, "wc.router"), query, cursor(rows, db + "." + c)))
    return History("wc_router", tuple(steps), replica.ROUTER)


def attempts(plan, index, before):
    """Invalid concerns must fail at command level and leave all observations unchanged."""
    write = plan.steps[index]
    require(before and type(write.expect) is Contains and "writeConcernError" in write.expect.absent,
            "observable acknowledged write")
    steps = list(plan.steps[:index])
    rejected = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY},
                        ("writeErrors", "writeConcernError"))
    for wc in INVALID:
        steps.append(Step((*WIRE, "wc.preflight"), add(write.request, wc), rejected))
        steps.extend(before)
    steps.append(replace(write, rules=(*write.rules, "wc.journal"), request=add(write.request, JOURNALED)))
    return replace(plan, steps=(*steps, *plan.steps[index + 1:]))


def output_fixture(action, label):
    o = Output(label)
    o.insert(o.source, map_reduce.input_rows())
    o.inspect()
    o.read(o.source)
    index = len(o.steps)
    if action == "mapReduce":
        map_reduce.run(o, o.destination.collection)
        map_reduce.observe(o)
    else:
        require(action == "aggregate", "output mode")
        o.run([{"$sort": {"_id": 1}}, {"$out": o.destination.collection}])
        o.read(o.destination)
        o.read(o.source)
    return o.finish(), index, o.steps[1:index]


def fixture(action, label, *, replica_set=False):
    """Prepare the same input and predicted postconditions before choosing the concern."""
    require(action in ACTIONS, "write concern fixture")
    if action in ("aggregate", "mapReduce"):
        return output_fixture(action, label)
    m = Model(label, "items", "catalog_" + label)
    c, doc, extra = m.collection, {"_id": 1, "type": "oak"}, {"_id": 2, "type": "willow"}
    m.issue({"insert": c, "documents": [doc]})

    def observe():
        m.issue({"find": c, "sort": {"_id": 1}})
        if action == "createIndexes":
            m.issue({"listIndexes": c})

    observe()
    index = len(m.steps)
    if action == "insert":
        m.issue({"insert": c, "documents": [extra]})
    elif action == "createIndexes":
        m.issue({"createIndexes": c, "indexes": [{"key": {"type": 1}, "name": "type_index"}]})
    elif action == "update":
        update = {"q": {"_id": 1}, "u": [{"$set": {"type": "ginkgo"}}]}
        m.issue({"update": c, "updates": [update]})
    elif action in ("change", "pipeline", "remove"):
        change = {"$set": {"type": "ginkgo"}}
        op = {"remove": True} if action == "remove" else {"update": [change] if action == "pipeline" else change}
        m.issue({"findAndModify": c, "query": {"_id": 1}, **op})
    elif replica_set:
        replacement = {"_id": 1, "type": "willow"}
        op = oplog_replay.entry(m, "u", replacement, o2={"_id": 1})
        m.steps.append(routing.admin("mode.replay", {"applyOps": [op]}, oplog_replay.applied(1)))
        m.state.data[1] = replacement
    else:
        op = oplog_replay.entry(m, "i", extra)
        m.steps.append(routing.admin("wc.apply", {"applyOps": [op]}, oplog_replay.applied(1)))
        m.state.data[extra["_id"]] = extra
    observe()
    return m.finish(), index, m.steps[1:index]


def standalone(action):
    prefix = "wc_" if action in ("aggregate", "mapReduce") else "wc_write_"
    return attempts(*fixture(action, prefix + action))


MAJORITY = {"w": "majority", "wtimeout": 8000}


def majority(step):
    require(step.command in ("appendOplogNote", "shardCollection", "movePrimary", "enableSharding",
                             "refineCollectionShardKey", "setAllowMigrations", "setIndexCommitQuorum")
            and "writeConcernError" in step.expect.absent, "acknowledged metadata operation")
    return replace(step, rules=(*step.rules, "wc.majority"), request=add(step.request, MAJORITY))


def note():
    data = {"msg": "wc_majority_note", "purpose": "explicit"}
    steps = (oplog.lookup(data), majority(oplog.note(1, data)), oplog.lookup(data, "observed"))
    return History("wc_majority_note", steps, "replica")


CARDINALITY = "shardedClusterCardinalityForDirectConns"


def primary(*, pair=False):
    """Hold the database and destination constant across independent fresh deployments."""
    require(type(pair) is bool, "one or two initialized shards")
    name = "wc_primary_pair" if pair else "wc_primary"
    info = ok(clusterParameters=[Contains({"_id": CARDINALITY, "hasTwoOrMoreShards": pair})])
    status = routing.admin("wc.cardinality", {"getClusterParameter": CARDINALITY}, info, member=True)
    steps = [status]
    if pair:
        steps.append(owners.DataStep(status.rules, status.request, status.expect))
    for shard in ([routing.SHARD, owners.SHARD] if pair else [routing.SHARD]):
        db = "route_concern_primary" + ("_second" if shard == owners.SHARD else "")
        cmd = {"find": "databases", "filter": {"_id": db}, "projection": {"_id": 1, "primary": 1}, "$db": "config"}
        observed = Step((*WIRE, "wc.catalog_primary"), cmd, cursor([{"_id": db, "primary": shard}], "config.databases"))
        select = owners.assignment(db, shard)[1] if pair else routing.enable(db, shard)
        steps.extend([majority(select), observed])
        attempt = {"movePrimary": db, "to": shard}
        if pair:
            again = routing.admin("wc.primary", attempt, ok())
            explicit = majority(again)
        else:
            again = routing.admin("wc.restricted", attempt, replace(fail(20), absent=("writeConcernError",)))
            explicit = replace(again, request=add(again.request, MAJORITY))
        steps.extend((again, observed, explicit, observed))
    return History(name, tuple(steps), replica.SHARDS if pair else replica.ROUTER)


def metadata(p):
    """Check the ordered shard key and whether the migration prohibition is recorded."""
    cmd = {"find": "collections", "filter": {"_id": p.ns},
           "projection": {"_id": 1, "key": 1, "permitMigrations": 1}, "$db": "config"}
    fields = {"_id": p.ns, "key": OrderedDocument(dict(p.key))}
    if not p.migratable:
        fields["permitMigrations"] = False
    return Step((*WIRE, "wc.catalog"), cmd, cursor([fields], "config.collections"))


def migrations():
    p = refinement.Refinement("wc")
    p.m.steps = [majority(s) if s.command == "shardCollection" else s for s in p.m.steps]
    p.m.steps.append(metadata(p))
    bad = routing.admin("wc.migration_type", {"setAllowMigrations": p.ns, "allowMigrations": "false"}, fail(14))
    p.m.steps.extend((replace(bad, invalid_type="allowMigrations"), metadata(p)))
    for allow in (False, True):
        p.migrations(allow)
        p.m.steps[-1] = majority(p.m.steps[-1])
        p.m.steps.append(metadata(p))
    p.build("candidate", refinement.EXTENDED)
    p.refine(refinement.EXTENDED)
    p.m.steps[-1] = majority(p.m.steps[-1])
    p.m.steps.append(metadata(p))
    return refinement.finish(p)


def histories():
    for name in ("find", "distinct", "count", "mapReduce"):
        yield read_only(name)
    for action in ACTIONS:
        yield standalone(action)
    yield router()
    yield note()
    yield primary()
    yield primary(pair=True)
    yield migrations()
