"""Observe a labeled, indivisible chunk before and after clearing its flag."""

from dataclasses import replace

from . import owners, partitions, placement, ranges, replica, routing
from .model import Model
from .terms import Bind, History, IfPresent, Kind, Number, Ref, RepeatedText, Step, fail, ok, require


SUITE = "jumbo"
WAIT = "jumbo.await"
MIB = 1024 * 1024
KEY = 4
UUID = Ref("jumboCollection", Kind.UUID)


def data():
    # The payload alone puts the collection over the migration threshold.
    return [{"_id": i, "code": KEY, "payload": RepeatedText(chr(ord("A") + i), MIB // 4)}
            for i in range(16)]


def flag(marked, owner=routing.SHARD):
    require(owner in (routing.SHARD, owners.SHARD), "known interval owner")
    row = {"min": ranges.point(KEY), "max": ranges.point(KEY + 1),
           "shard": owner, "jumbo": True if marked else IfPresent(False)}
    return placement.cursor([row], "config.chunks")


def observe(marked, *, wait=False, owner=routing.SHARD):
    require(type(marked) is bool and (marked or not wait), "wait only for the balancer to set the label")
    query = {"find": "chunks", "filter": {"uuid": UUID, "min.code": KEY},
             "projection": {"_id": 0, "min": 1, "max": 1, "shard": 1, "jumbo": 1}, "$db": "config"}
    rule = WAIT if wait else "jumbo.observe"
    return Step((*routing.WIRE, rule), query, flag(marked, owner), pending=flag(False, owner) if wait else None)


def reopen(ns, marked):
    for step in owners.reopen():
        if step.reopen_before:
            step = replace(step, preserve=(UUID.name,))
        yield step
    yield routing.admin("jumbo.restart", {"balancerStatus": 1}, ok(mode="off", inBalancerRound=False))
    query = {"find": "collections", "filter": {"_id": ns}, "projection": {"_id": 0, "uuid": 1},
             "$db": "config"}
    yield Step((*routing.WIRE, "jumbo.restart"), query, placement.cursor([{"uuid": UUID}], "config.collections"))
    yield observe(marked)


def clear(ns, selector, restart=None):
    require(selector in ("bounds", "find"), "one range selector")
    bounds = ranges.bounds(KEY, KEY + 1)
    exact, point = {"bounds": bounds}, {"find": ranges.point(KEY)}
    request = {"clearJumboFlag": ns}
    yield routing.admin("balance.toggle", {"balancerStart": 1}, ok())
    yield observe(True, wait=True)
    yield routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())
    yield observe(True)
    if restart == "marked":
        yield from reopen(ns, True)
    if selector == "bounds":
        yield routing.admin("chunk.clear_bounds", {**request, "bounds": ranges.bounds(KEY, KEY + 2)}, fail())
    else:
        yield routing.admin("chunk.clear_select", {**request, **point, **exact}, fail())
    yield observe(True)
    yield routing.admin("jumbo.clear", {**request, **(exact if selector == "bounds" else point)}, ok())
    yield observe(False)
    if restart == "cleared":
        yield from reopen(ns, False)


def setup(name):
    m = Model(name, "items", "route_" + name)
    ns = m.database + "." + m.collection
    _, choose = owners.assignment(m.database, routing.SHARD)
    m.steps.extend((choose, routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())))
    m.steps.append(Step((*routing.WIRE, "catalog.create"), {"create": m.collection, "$db": m.database}, ok()))
    m.steps.append(routing.admin("placement.automatic", {"shardCollection": ns, "key": placement.RANGE}, ok()))
    command = {"configureCollectionBalancing": ns, "chunkSize": 1, "enableAutoMerger": False}
    m.steps.append(routing.admin("placement.configure", command, ok()))
    for cut in (KEY, KEY + 1):
        m.steps.append(routing.admin("chunk.middle", {"split": ns, "middle": ranges.point(cut)}, ok()))
    partitions.read_config(m, "collections", {"_id": ns}, {"uuid": 1}, [{"uuid": Bind(UUID.name, UUID.kind)}])
    return m, ns


def program(selector, *, restart=None):
    require(restart is None or (selector == "bounds" and restart in ("marked", "cleared")),
            "one interruption in a stopped balancer phase")
    name = "jumbo_" + (restart or selector)
    m, ns = setup(name)
    m.issue({"insert": m.collection, "documents": data()}, sequence="documents")
    m.steps.append(observe(False))
    m.steps.extend(clear(ns, selector, restart))
    if selector == "find":
        # The same documents still prevent splitting when the next move is attempted.
        m.steps.extend(clear(ns, "bounds"))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    read = m.steps[-1]
    roles = (*routing.WIRE, "jumbo.contents")
    m.steps[-1] = replace(read, rules=(*read.rules, "jumbo.contents"))
    m.steps.append(replace(read, rules=roles, on_member=True))
    m.steps.append(owners.DataStep(roles, read.request, placement.cursor([], ns)))
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program("bounds"), program("find")]


def neighbor(key):
    require(key in (KEY - 1, KEY + 1), "a separate interval on one side of the target")
    name = "jumbo_neighbor_" + ("lower" if key < KEY else "upper")
    m, ns = setup(name)
    rows = data()
    rows.append({"_id": len(rows), "code": key})
    # Even counting the extra document, the hot key exceeds the default
    # document limit using the payload bytes alone as a lower bound.
    require((len(rows) - 1) * sum(r["payload"].size for r in rows[:-1]) > 2 * MIB * len(rows),
            "the average object size includes the small neighboring record")
    m.issue({"insert": m.collection, "documents": rows}, sequence="documents")
    m.steps.append(observe(False))
    m.steps.extend(clear(ns, "bounds"))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    m.steps[-1] = replace(m.steps[-1], rules=(*m.steps[-1].rules, "jumbo.neighbor"))
    # The small interval is free to move. Only assert ownership of the
    # indivisible interval on direct member connections.
    m.issue({"find": m.collection, "filter": ranges.point(KEY), "sort": {"_id": 1}})
    read = m.steps[-1]
    roles = (*routing.WIRE, "jumbo.neighbor")
    m.steps[-1] = replace(read, rules=(*read.rules, "jumbo.neighbor"))
    m.steps.append(replace(read, rules=roles, on_member=True))
    m.steps.append(owners.DataStep(roles, read.request, placement.cursor([], ns)))
    return History(name, m.finish().steps, replica.SHARDS)


def status(ns, size, compliant):
    require(size in (1, 2) and type(compliant) is bool, "expected threshold state")
    expected = ok(balancerCompliant=compliant, chunkSize=Number(size))
    if compliant:
        expected = replace(expected, absent=(*expected.absent, "firstComplianceViolation"))
    else:
        expected = ok(balancerCompliant=False, firstComplianceViolation="chunksImbalance",
                      chunkSize=Number(size))
    step = Step((*routing.WIRE, "jumbo.imbalance", "placement.status"),
                {"balancerCollectionStatus": ns, "$db": "admin"}, expected)
    return placement.sized(step, "jumbo.size", size)


def threshold():
    name = "jumbo_threshold"
    m, ns = setup(name)
    rows = [{**r, "code": KEY - r["_id"] % 2} for r in data()]
    m.issue({"insert": m.collection, "documents": rows}, sequence="documents")
    m.steps.append(status(ns, 1, False))
    for size in (2, 1):
        cmd = {"configureCollectionBalancing": ns, "chunkSize": size}
        m.steps.append(routing.admin("placement.configure", cmd, ok()))
        m.steps.append(status(ns, size, size == 2))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return History(name, m.finish().steps, replica.SHARDS)


def mixed():
    return [neighbor(KEY - 1), neighbor(KEY + 1), threshold()]


def recovery():
    return [program("bounds", restart=phase) for phase in ("marked", "cleared")]
