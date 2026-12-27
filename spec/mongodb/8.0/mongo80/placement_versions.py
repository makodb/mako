"""Cross-check routed versions against a single-chunk collection and its database."""

from dataclasses import replace

from . import bulk, placement, sample_markers
from .routing import SHARD, WIRE, admin
from .terms import Bag, Bind, Contains, Kind, ObjectId, Ref, Step, Timestamp, fail, ok

SUITE = "placement-versions"
GOSSIP = "routingCacheGossip"
REQUEST = "requestGossipRoutingCache"
FLAG = "featureFlagShardedAggregationCatalogCacheGossiping"
DOC = {"_id": 1, "code": 5}
STALE = {"e": ObjectId(bytes.fromhex("1234567890abcdef12345678")),
         "t": Timestamp((1 << 32) + 1), "v": Timestamp((99 << 32) + 10101)}


def config(table, query, row):
    request = {"find": table, "filter": query, "$db": "config"}
    return Step((*WIRE, "versions.catalog"), request, placement.cursor([Contains(row)], "config." + table))


def database_version(db):
    fields = {"uuid": Kind.UUID, "timestamp": Kind.LOGICAL_TIME, "lastMod": Kind.POSITIVE}
    expected = {k: Bind("db_" + k, kind) for k, kind in fields.items()}
    row = {"_id": db, "primary": SHARD, "version": Contains(expected)}
    return config("databases", {"_id": db}, row), {k: Ref(b.name, b.kind) for k, b in expected.items()}


def collection_version(steps, ns, label):
    uid = Bind(label + "_uuid", Kind.UUID, fresh=True)
    epoch = Bind(label + "_epoch", Kind.OBJECT_ID, fresh=True)
    stamp = Bind(label + "_stamp", Kind.LOGICAL_TIME)
    major = Bind(label + "_placement", Kind.LOGICAL_TIME)
    row = {"_id": ns, "uuid": uid, "lastmodEpoch": epoch, "timestamp": stamp, "key": placement.RANGE}
    steps.append(config("collections", {"_id": ns}, row))
    query = {"uuid": Ref(uid.name, uid.kind)}
    steps.append(config("chunks", query, {**query, "lastmod": major, "shard": SHARD}))
    return {k: Ref(b.name, b.kind) for k, b in (("e", epoch), ("t", stamp), ("v", major))}


def setup(label, sharded):
    p = placement.Placement("versions_" + label)
    if sharded:
        p.shard()
    p.m.issue({"insert": p.c, "documents": [DOC]})
    p.m.issue({"find": p.c})
    return p


def versioned(sharded, *, write=False):
    field = "shardVersion" if sharded else "databaseVersion"
    p = setup(field.lower() + ("_bulk" if write else "_read"), sharded)
    steps = p.m.steps
    if sharded:
        version = collection_version(steps, p.ns, "items")
        old = STALE
    else:
        bind, version = database_version(p.db)
        steps.append(bind)
        old = {**version, "timestamp": Timestamp((1 << 32) + 1)}
    steps.append(sample_markers.internal_client())
    if write:
        b = bulk.Bulk(p.db, (p.c,))
        new = {"_id": 2, "code": 7}
        b.issue([{"insert": 0, "document": new}], sequences=False)
        step, = b.steps
        cmd = {**step.request, "nsInfo": [{"ns": p.ns, field: version}], "writeConcern": {}}
        steps.append(replace(step, request=cmd, on_member=True, rules=(*step.rules, "versions.bulk")))
        p.m.state.data[new["_id"]] = new
    else:
        find = {"find": p.c, "filter": {"code": 5}, "readConcern": {}, "$db": p.db}
        accepted = placement.cursor([DOC], p.ns)
        for v, reply in ((version, accepted), (old, fail(13388 if sharded else 249)), (version, accepted)):
            steps.append(Step((*WIRE, "versions.read"), {**find, field: v}, reply, on_member=True))
    p.m.issue({"find": p.c, "sort": {"_id": 1}})
    return p.finish()


def ask(p, names, answers, *, member=True):
    request = {"aggregate": p.c, "pipeline": [], "cursor": {}, REQUEST: names, "$db": p.db}
    expected = placement.cursor([DOC], p.ns)
    if answers:
        rows = Bag([{"nss": ns, "collectionVersion": version} for ns, version in answers.items()])
        expected = replace(expected, fields={**expected.fields, GOSSIP: rows})
    else:
        expected = replace(expected, absent=(*expected.absent, GOSSIP))
    return Step((*WIRE, "versions.gossip"), request, expected, on_member=member)


def cache():
    p = setup("gossip", True)
    steps = p.m.steps
    second = p.db + ".other"
    steps.append(admin("versions.seed", {"shardCollection": second, "key": placement.RANGE}, ok()))
    steps.append(Step((*WIRE, "versions.seed"), {"find": "other", "$db": p.db}, placement.cursor([], second)))
    steps.append(admin("versions.flag", {"getParameter": 1, FLAG: 1},
                       ok(**{FLAG: Contains({"value": True})}), member=True))
    first = collection_version(steps, p.ns, "first")
    other = collection_version(steps, second, "other")
    names = [p.ns, second]
    steps.append(ask(p, [], {}))
    steps.append(ask(p, [*names, p.db + ".absent"], {p.ns: first, second: other}))
    steps.append(admin("versions.flush", {"flushRouterConfig": second}, ok(), member=True))
    steps.append(ask(p, names, {p.ns: first}))
    steps.append(ask(p, names, {}, member=False))
    return p.finish()


def histories():
    from . import declared_shared as types
    yield types.before(cache(), types.VERSION, REQUEST)
    for sharded in (False, True):
        key = "shardVersion" if sharded else "databaseVersion"
        yield types.before(versioned(sharded), types.VERSION, key, command="find")
        yield types.before(versioned(sharded, write=True), types.VERSION, "nsInfo[]." + key, command="bulkWrite")
