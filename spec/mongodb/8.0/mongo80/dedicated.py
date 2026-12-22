"""Convert a config shard with an independent recipient and restore it."""

from dataclasses import replace

from . import owners, replica, routing
from .model import Model
from .terms import Bag, Contains, History, IfPresent, Kind, Long, Number, OneOf, Step, fail, ok, require


SUITE = "dedicated-config"
COMMAND = "transitionToDedicatedConfigServer"
RESTART = "dedicated.restart"


def members(mode):
    require(mode in ("draining", "only", "restore"), "known membership phase")
    rows = []
    for row in owners.registered().members:
        config = row.fields["_id"] == routing.SHARD
        if config and mode == "only":
            continue
        draining = True if config and mode == "draining" else IfPresent(False)
        rows.append(replace(row, fields={**row.fields, "draining": draining}))
    return Bag(rows)


def listing(mode):
    return routing.admin("dedicated." + mode, {"listShards": 1}, ok(shards=members(mode)))


def catalog():
    query = {"find": "shards", "filter": {}, "$db": "config",
             "projection": {"_id": 1, "host": 1, "state": 1, "draining": 1, "maxSize": 1}}
    cursor = Contains({"ns": "config.shards", "id": Long(0), "firstBatch": members("only")})
    return Step((*routing.WIRE, "dedicated.only"), query, ok(cursor=cursor))


def ongoing(db=None):
    # No application chunks start on config. The number of internal
    # chunks in flight is not selected by the application.
    remaining = Contains({"chunks": Kind.NONNEGATIVE, "dbs": Number(int(db is not None), True),
                          "jumboChunks": Number(0, True), "collectionsToMove": Number(0, True)})
    return ok(state="ongoing", remaining=remaining, dbsToMove=[db] if db else IfPresent([]),
              collectionsToMove=IfPresent([]))


def completion():
    # The 8.0 config-shard procedure permits a separate cleanup phase
    # once all chunks and databases have left the donor.
    done = ok(state="completed", shard=routing.SHARD)
    empty = Contains({key: IfPresent(Number(0, True))
                      for key in ("chunks", "jumboChunks", "dbs", "collectionsToMove")})
    cleanup = ok(state="pendingDataCleanup", pendingRangeDeletions=IfPresent(Kind.NONNEGATIVE),
                 firstNonEmptyCollection=IfPresent(Kind.STRING), remaining=IfPresent(empty),
                 dbsToMove=IfPresent([]), collectionsToMove=IfPresent([]))
    return Step((*routing.WIRE, "dedicated.complete", "dedicated.cleanup"),
                {COMMAND: 1, "$db": "admin"}, done, pending=OneOf((ongoing(), cleanup)))


def restart(mode):
    # Reuse both direct flushes and the two readiness checks. The
    # membership after restart depends on the point of interruption.
    flush_data, flush_config, ready, peer, hello, _, identity = owners.reopen()
    yield flush_data
    yield flush_config
    for step in (ready, peer, hello, listing(mode), identity):
        rules = tuple(k for k in step.rules if k != "owners.restart")
        yield replace(step, rules=(*rules, RESTART))


def read(m):
    owners.route(m, {"find": m.collection, "sort": {"_id": 1}})
    yield m.steps.pop()
    # The dedicated config server is used only for cluster metadata.
    yield next(owners.resident(m, owners.SHARD))


def write(db, label, shard):
    m = Model(db, "items", db)
    owners.route(m, {"insert": m.collection, "documents": owners.items(label)})
    yield m.steps.pop()
    owners.route(m, {"find": m.collection, "sort": {"_id": 1}})
    yield m.steps.pop()
    if shard == owners.SHARD:
        yield next(owners.resident(m, shard))
    else:
        yield from owners.resident(m, shard)


def program(phase):
    require(phase in ("empty", "primary", "draining", "only"), "known conversion schedule")
    base = "route_convert_" + phase
    db, assigned, choice, local = (base + suffix for suffix in ("_db", "_assigned", "_choice", "_local"))
    existing = Model(base, "records", base)
    _, select = owners.assignment(base, owners.SHARD)
    steps = [select, owners.primary_row(base, owners.SHARD)]
    owners.route(existing, {"insert": existing.collection, "documents": owners.items("before")})
    steps.extend((existing.steps.pop(), *read(existing)))

    waiting = phase != "empty"
    if waiting:
        _, select = owners.assignment(db, routing.SHARD)
        steps.extend((select, owners.primary_row(db, routing.SHARD)))
    started = ok(state="started", shard=routing.SHARD, dbsToMove=[db] if waiting else IfPresent([]),
                 collectionsToMove=IfPresent([]))
    steps.append(routing.admin("dedicated.start", {COMMAND: 1}, started))
    if waiting:
        steps.append(listing("draining"))
        if phase == "draining":
            steps.extend(restart("draining"))
            steps.extend(read(existing))
        steps.append(routing.admin("dedicated.blocked", {COMMAND: 1}, ongoing(db)))
        steps.extend((owners.primary_row(db, routing.SHARD), owners.change(db, owners.SHARD),
                      owners.primary_row(db, owners.SHARD)))

    steps.extend((completion(), listing("only"), catalog(), owners.identity(True)))
    if phase == "only":
        steps.extend(restart("only"))
        steps.append(catalog())
    steps.extend((owners.primary_row(base, owners.SHARD), *read(existing)))
    owners.route(existing, {"update": existing.collection, "updates": [{"q": {"_id": 3}, "u": {"$inc": {"v": 7}}}]})
    steps.extend((existing.steps.pop(), *read(existing)))
    if waiting:
        steps.extend((owners.primary_row(db, owners.SHARD), *write(db, "moved", owners.SHARD)))
    steps.append(routing.admin("dedicated.choose", {"enableSharding": assigned, "primaryShard": routing.SHARD}, fail()))
    for name, opts in ((assigned, {"primaryShard": owners.SHARD}), (choice, {})):
        steps.append(routing.admin("dedicated.choose", {"enableSharding": name, **opts}, ok()))
        steps.extend((owners.primary_row(name, owners.SHARD), *write(name, "dedicated", owners.SHARD)))

    steps.extend((routing.admin("dedicated.restore", {"transitionFromDedicatedConfigServer": 1}, ok()),
                  listing("restore"), owners.primary_row(base, owners.SHARD), *read(existing)))
    _, select = owners.assignment(local, routing.SHARD)
    steps.extend((select, owners.primary_row(local, routing.SHARD), *write(local, "restored", routing.SHARD)))
    return History("dedicated_" + phase, tuple(steps), replica.SHARDS)


def histories():
    return [program("empty"), program("primary")]


def recovery():
    return [program("draining"), program("only")]
