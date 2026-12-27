"""A single sharded user range evacuated by the balancer during conversion."""

from dataclasses import replace

from . import dedicated, dedicated_ranges, metadata_cluster, metadata_indexes, owners, partitions, placement, replica, routing
from .model import Model
from .terms import (Bag, Bind, BsonLimit, Contains, History, IfPresent, Kind, Number, Ref, Step,
                    WallDelay, WithinDelay, fail, ok, require)


SUITE = "dedicated-auto"
WAIT = "dedicated.migrate"
UUID = Ref("partitionId", Kind.UUID)
DATA = "dedicated.migrated_data"
INDEX = "dedicated.range_indexes"
RANK = metadata_cluster.Index("rank_asc", "rank")
TTL = metadata_indexes.SHORT
DELAY = "orphanCleanupDelaySecs"
SECONDS = 15
CLOCK = "dedicated.deletion_clock"
ORPHANS = "dedicated.orphans"
QUEUED = "dedicated.queued_cleanup"
TASK = "dedicated.deletion_task"
SHORT = "dedicated.short_cleanup"
TASK_ID = Ref("deletionTask", Kind.UUID)
EARLY = "dedicated.deletion_interval"
WATCH = "dedicated_auto_watched"
NAMESPACE = "route_" + WATCH + ".items"


def identity(m, shard):
    require(shard in (owners.SHARD, routing.SHARD), "physical catalog member")
    query = {"listCollections": 1, "filter": {"name": m.collection}, "cursor": {}, "$db": m.database}
    row = Contains({"name": m.collection, "type": "collection", "info": Contains({"uuid": UUID})})
    args = ((*routing.WIRE, "dedicated.identity"), query, placement.cursor([row], m.database + ".$cmd.listCollections"))
    return owners.DataStep(*args) if shard == owners.SHARD else Step(*args, on_member=True)


def moved():
    query = {"find": "chunks", "filter": {"uuid": UUID}, "projection": {"_id": 0, "shard": 1}, "$db": "config"}
    return Step((*routing.WIRE, WAIT), query, placement.cursor([{"shard": owners.SHARD}], "config.chunks"),
                pending=placement.cursor([{"shard": routing.SHARD}], "config.chunks"))


def parameter(seconds, *, change):
    require(type(change) is bool and type(seconds) is int and seconds in (15, 240, 900), "private delay setting")
    rule = "dedicated.deletion_delay"
    if change:
        yield routing.admin(rule, {"setParameter": 1, DELAY: seconds}, ok(), member=True)
    yield routing.admin(rule, {"getParameter": 1, DELAY: 1}, ok(**{DELAY: Number(seconds, True)}), member=True)


def donor_clock(*, before):
    start = Bind("beforeMigration", Kind.WALL_TIME)
    when = start if before else WallDelay(Ref(start.name, start.kind), SECONDS * 1000)
    return routing.admin(CLOCK, {"hello": 1}, ok(localTime=when), member=True)


def deletion_task(phase):
    return observe_task(phase, TASK, NAMESPACE, BsonLimit.MAX_KEY, 4)


def observe_task(phase, rule, namespace, maximum, count):
    """Observe the donor's record without changing or extending the migration."""
    require(phase in ("absent", "ready", "retained"), "one observed task phase")
    query = {"collectionUuid": UUID}
    if phase == "ready":
        query["pending"] = {"$exists": False}
    request = {"find": "rangeDeletions", "filter": query, "$db": "config"}
    task = {"_id": Bind(TASK_ID.name, TASK_ID.kind) if phase == "ready" else TASK_ID,
            "nss": namespace, "collectionUuid": UUID, "donorShardId": routing.SHARD,
            "range": {"min": {"_id": BsonLimit.MIN_KEY}, "max": {"_id": maximum}},
            "whenToClean": "delayed", "numOrphanDocs": Number(count, True)}
    ns = "config.rangeDeletions"
    empty = placement.cursor([], ns)
    found = placement.cursor([Contains(task, ("pending",))], ns)
    return Step((*routing.WIRE, rule), request, empty if phase == "absent" else found, on_member=True,
                pending=empty if phase == "ready" else None)


def bounded_wait():
    request = {"cleanupOrphaned": NAMESPACE, "startingFromKey": {"_id": 50}, "maxTimeMS": 1000}
    return routing.admin(SHORT, request, fail(50), member=True)


def check_window(seconds, *, rule=EARLY):
    require(type(seconds) is int and seconds in (SECONDS, 240), "short or increased delay")
    interval = WithinDelay(Ref("beforeMigration", Kind.WALL_TIME), seconds * 1000)
    return routing.admin(rule, {"hello": 1}, ok(localTime=interval), member=True)


def cleanup(ns):
    # A later change may only affect newly created tasks. The old range
    # must become clean within the harness budget without a stepdown.
    yield from parameter(240, change=True)
    yield routing.admin(ORPHANS, {"cleanupOrphaned": ns}, ok(), member=True)
    yield donor_clock(before=False)
    yield from parameter(SECONDS, change=True)


def data(m, request):
    m.issue(request)
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, DATA))


def build(m):
    # The router need only acknowledge the builds. Check the actual
    # definitions on the owner, independent of per-shard result fields.
    for index in (RANK, TTL):
        request = {"createIndexes": m.collection, "indexes": [index.specification()], "$db": m.database}
        m.state.catalog.create_indexes(request["indexes"], m.state.data, set())
        require(m.state.catalog.indexes.get(index.name) == index.specification(), "ready source index")
        m.steps.append(Step((*routing.WIRE, INDEX), request, ok()))


def ready_index(index):
    spec = metadata_indexes.index_pattern(index)
    if index == metadata_indexes.PRIMARY:
        return spec
    options = {k: IfPresent(False) for k in ("hidden", "sparse", "unique")}
    absent = ("partialFilterExpression",) + (("expireAfterSeconds",) if index.seconds is None else ())
    return Contains({**spec.fields, **options}, absent)


def check_indexes(m, shard):
    require(shard in (routing.SHARD, owners.SHARD), "one physical index owner")
    query = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
    entries = Bag([ready_index(i) for i in (metadata_indexes.PRIMARY, RANK, TTL)])
    args = ((*routing.WIRE, INDEX), query, placement.cursor(entries, m.database + "." + m.collection))
    m.steps.append(owners.DataStep(*args) if shard == owners.SHARD else Step(*args, on_member=True))
    m.issue({"find": m.collection, "filter": {"rank": {"$gte": 5}}, "hint": RANK.name, "sort": {"_id": 1}})
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, INDEX))


def verify(m, ranges, indexed):
    partitions.catalog(m, ranges)
    m.steps.append(identity(m, owners.SHARD))
    if indexed:
        check_indexes(m, owners.SHARD)
    data(m, {"find": m.collection, "sort": {"_id": 1}})
    recipient = next(owners.resident(m, owners.SHARD))
    m.steps.append(replace(recipient, rules=(*routing.WIRE, DATA)))


def queued_completion():
    step = dedicated.completion()
    return replace(step, rules=(*step.rules, QUEUED))


def program(phase, *, indexed=False):
    draining = phase in ("cleanup", "watched")
    require(type(indexed) is bool and (phase in ("move", "restart") or (phase == "complete" or draining) and not indexed),
            "one evacuation schedule")
    name = "dedicated_auto_" + phase + ("_indexed" if indexed else "")
    m = Model(name, "items", "route_" + name)
    db = m.database
    ranges = dedicated_ranges.single(m)
    if indexed:
        build(m)
        check_indexes(m, routing.SHARD)
    if draining:
        m.steps.extend((*parameter(900, change=False), *parameter(SECONDS, change=True)))
    m.steps.extend((identity(m, routing.SHARD), dedicated_ranges.start(db), dedicated.listing("draining"),
                    *dedicated_ranges.pending(db)))
    if phase == "watched":
        require(name == WATCH and db + "." + m.collection == NAMESPACE, "fixed monitored namespace")
        m.steps.append(deletion_task("absent"))
    if draining:
        m.steps.append(donor_clock(before=True))
    m.steps.extend((routing.admin("balance.toggle", {"balancerStart": 1}, ok()), moved()))
    ranges.move(owners.SHARD, point=0)
    if phase == "watched":
        m.steps.extend((deletion_task("ready"), bounded_wait(), deletion_task("retained"), check_window(SECONDS)))
    if draining:
        m.steps.extend(cleanup(db + "." + m.collection))
    if phase == "watched":
        m.steps.extend((deletion_task("absent"), check_window(240)))
    verify(m, ranges, indexed)
    data(m, {"update": m.collection, "updates": [{"q": {"_id": 0}, "u": {"$inc": {"rank": 9}}}]})
    if phase == "restart":
        m.steps.extend(replace(s, preserve=(UUID.name,)) if s.reopen_before else s
                       for s in dedicated.restart("draining"))
    verify(m, ranges, indexed)
    m.steps.extend((owners.primary_row(db, routing.SHARD),
                    routing.admin("dedicated.migrated_primary", {"movePrimary": db, "to": owners.SHARD}, ok()),
                    owners.primary_row(db, owners.SHARD)))
    data(m, {"insert": m.collection, "documents": [partitions.row(11)]})
    verify(m, ranges, indexed)
    if phase == "complete" or draining:
        completion = queued_completion() if phase == "complete" else dedicated.completion()
        m.steps.extend((completion, dedicated.listing("only"), dedicated.catalog(),
                        owners.primary_row(db, owners.SHARD)))
        verify(m, ranges, indexed)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return (program("move"), program("complete"), program("move", indexed=True), program("cleanup"),
            program("watched"))


def recovery():
    return (program("restart"), program("restart", indexed=True))
