"""Evacuation of three stable intervals during config shard conversion."""

from dataclasses import replace
from itertools import product

from . import dedicated, dedicated_auto as auto, dedicated_ranges, owners, partitions, placement, replica, routing
from . import partition_distribution as stats, partition_moves as moves
from .terms import Bind, History, Kind, OneOf, Ref, Step, WithinDelay, fail, ok, require


SUITE = "partition-drain"
WAIT = "partition.drain"
ROWS = "partition.preserved"
TASK = "partition.left_task"
WINDOW = "partition.left_interval"
WATCH = "partition_drain_left_indexed_cleanup"
NAMESPACE = "route_partition_drain_left_indexed.items"
LOCAL, EAST = routing.SHARD, owners.SHARD
LAYOUTS = {"left": (LOCAL, EAST, EAST), "right": (EAST, EAST, LOCAL),
           "both": (LOCAL, EAST, LOCAL), "all": (LOCAL, LOCAL, LOCAL)}


def migrated(layout):
    require(layout in LAYOUTS, "known source map")
    query = {"find": "chunks", "filter": {"uuid": auto.UUID}, "projection": {"_id": 0, "shard": 1},
             "sort": {"min._id": 1}, "$db": "config"}

    def reply(shards):
        return placement.cursor([{"shard": shard} for shard in shards], "config.chunks")

    # The balancer may choose any still-local interval. Do not constrain
    # the order, lose an interval, or allow a remote range to return.
    options = [(LOCAL, EAST) if shard == LOCAL else (EAST,) for shard in LAYOUTS[layout]]
    waiting = tuple(reply(shards) for shards in product(*options) if LOCAL in shards)
    return Step((*routing.WIRE, WAIT), query, reply([EAST] * 3), pending=OneOf(waiting))


def prepare(layout, indexed, restart, *, name=None):
    require(layout in LAYOUTS and type(indexed) is type(restart) is bool, "one evacuation")
    label = layout + ("_indexed" if indexed else "") + ("_restart" if restart else "")
    t = moves.Transfer("right", name=name or "partition_drain_" + label, distribute=layout != "all")
    m = t.m
    stats.equalize(m)
    if indexed:
        for owner in (LOCAL, EAST):
            if owner in t.map.shards:
                t.add_index(owner)
        m.state.catalog.create_indexes([moves.RANK.specification()], m.state.data, set())
    if layout in ("left", "right"):
        t.move(20 if layout == "left" else -7)
    require(tuple(t.map.shards) == LAYOUTS[layout], "initial placement")
    t.inspect()
    m.steps.append(routing.admin("placement.configure",
                   {"configureCollectionBalancing": t.ns, "enableAutoMerger": False}, ok()))
    return t


def inspect(t, indexed):
    m = t.m
    auto.verify(m, t.map, False)
    m.steps.extend(moves.physical(m, EAST, indexed))
    if indexed:
        m.issue({"find": m.collection, "filter": {"rank": {"$gte": 5}},
                 "hint": moves.RANK.name, "sort": {"_id": 1}})
        m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, ROWS))


def left_task(phase):
    return auto.observe_task(phase, TASK, NAMESPACE, 0, 2)


def short_wait():
    # The deprecated starting key lies beyond every orphan in this schedule.
    request = {"cleanupOrphaned": NAMESPACE, "startingFromKey": {"_id": 50}, "maxTimeMS": 1000}
    return routing.admin("partition.left_wait", request, fail(50), member=True)


def program(layout, *, indexed=False, restart=False, cleanup=False):
    require(type(cleanup) is bool and not (restart and cleanup), "one cleanup or recovery boundary")
    t = prepare(layout, indexed, restart)
    m, ranges = t.m, t.map
    retained = tuple(d for k, d in m.state.data.items() if ranges.owner(k) == LOCAL)
    stats.inspect(m, ranges, equal_sizes=True)
    m.steps.extend(auto.parameter(900, change=False))
    if cleanup:
        m.steps.extend(auto.parameter(auto.SECONDS, change=True))
    m.steps.extend((dedicated_ranges.start(m.database), dedicated.listing("draining"),
                    *dedicated_ranges.pending(m.database)))
    start = Bind("beforeDrain", Kind.WALL_TIME)
    watched = cleanup and indexed and layout == "left"
    if watched:
        require(t.ns == NAMESPACE and m.name + "_cleanup" == WATCH
                and sorted(d["_id"] for d in retained) == [-7, -1], "indexed left donor range")
        m.steps.append(left_task("absent"))
    if cleanup:
        m.steps.append(auto.donor_clock(before=True))
    else:
        m.steps.append(routing.admin(stats.CLOCK, {"hello": 1}, ok(localTime=start), member=True))
    m.steps.extend((routing.admin("balance.toggle", {"balancerStart": 1}, ok()), migrated(layout)))
    for point in (-7, 0, 20):
        if ranges.owner(point) == LOCAL:
            ranges.move(EAST, point=point)
    if watched:
        # A new owner in config.chunks does not establish that a delayed task is ready.
        m.steps.extend((left_task("ready"), short_wait(), left_task("retained"),
                        auto.check_window(auto.SECONDS, rule=WINDOW)))
    if cleanup:
        m.steps.extend(auto.cleanup(t.ns))
        if watched:
            m.steps.extend((left_task("absent"), auto.check_window(240, rule=WINDOW)))
        partitions.resident(m, ranges)
        retained = ()
    inspect(t, indexed)
    stats.inspect(m, ranges, retained=retained, equal_sizes=True)
    for k in (-7, 0, 20):
        auto.data(m, {"update": m.collection,
                      "updates": [{"q": {"_id": k}, "u": {"$inc": {"rank": 9}}}]})
    auto.data(m, {"insert": m.collection, "documents": [stats.new_row(27, True)]})
    inspect(t, indexed)
    stats.inspect(m, ranges, retained=retained, equal_sizes=True)
    if not cleanup:
        end = WithinDelay(Ref(start.name, start.kind), 900_000)
        m.steps.append(routing.admin(stats.CLOCK, {"hello": 1}, ok(localTime=end), member=True))
    if restart:
        m.steps.extend(replace(s, preserve=(auto.UUID.name,)) if s.reopen_before else s
                       for s in dedicated.restart("draining"))
        inspect(t, indexed)
    m.steps.extend((owners.primary_row(m.database, LOCAL),
                    routing.admin("dedicated.migrated_primary", {"movePrimary": m.database, "to": EAST}, ok()),
                    owners.primary_row(m.database, EAST)))
    inspect(t, indexed)
    return History(m.name + ("_cleanup" if cleanup else ""), m.finish().steps, replica.SHARDS)


def histories():
    return [program("left"), program("right", indexed=True), program("both", indexed=True),
            program("all"), program("left", indexed=True, cleanup=True)]


def recovery():
    return program("both", indexed=True, restart=True)
