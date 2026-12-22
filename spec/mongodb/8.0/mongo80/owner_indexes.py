"""Build an ordinary index through the router on two data owners."""

from dataclasses import replace

from . import dedicated_auto, metadata_indexes, owners, partitions, placement, replica, routing
from .catalog_client import CatalogClient
from .model import Model
from .terms import Bag, History, IfPresent, Number, ShardResult, ShardResults, Step, ok, require


SUITE = "owner-indexes"
BUILD, REPORT, LIST, CALL = "owner_index.build", "owner_index.report", "owner_index.list", "client.owner_index"
LOCAL, EAST = routing.SHARD, owners.SHARD
MEMBERS = {LOCAL: replica.MEMBER, EAST: owners.HOST}
RANK, LABEL, EXPIRY = dedicated_auto.RANK, metadata_indexes.PLAIN, metadata_indexes.SHORT
CASES = {"single": (RANK,), "pair": (RANK, LABEL), "ttl": (EXPIRY,),
         "repair_config": (RANK,), "repair_east": (RANK,), "restart": (RANK, EXPIRY)}


def reports(before, after):
    required, optional = [], []
    for shard, host in MEMBERS.items():
        start, end = before[shard], after[shard]
        require(type(start) is int and type(end) is int and 1 <= start <= end, "growing index catalog")
        result = ok(numIndexesBefore=IfPresent(Number(start, True)), numIndexesAfter=IfPresent(Number(end, True)),
                    createdCollectionAutomatically=IfPresent(False))
        (required if start < end else optional).append(ShardResult(host, result))
    return ok(raw=ShardResults(tuple(required), tuple(optional)))


def inspect(m, indexes):
    expected = Bag([dedicated_auto.ready_index(i) for i in (metadata_indexes.PRIMARY, *indexes)])
    ns = m.database + "." + m.collection
    body = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
    for shard in MEMBERS:
        m.steps.append(metadata_indexes.member(shard, "list", body, placement.cursor(expected, ns)))
    m.steps.append(Step((*routing.WIRE, LIST), body, placement.cursor(expected, ns)))
    check = {"checkMetadataConsistency": m.collection, "checkIndexes": True, "$db": m.database}
    m.steps.append(Step((*routing.WIRE, "diagnostic.scope", "diagnostic.index"), check, placement.cursor([])))


def program(case):
    require(case in CASES, "registered distributed index request")
    name = "owner_indexes_" + case
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=True)
    indexes = CASES[case]
    request = {"createIndexes": m.collection, "indexes": [i.specification() for i in indexes], "$db": m.database}
    before = dict.fromkeys(MEMBERS, 1)
    after = dict.fromkeys(MEMBERS, 1 + len(indexes))
    if case.startswith("repair_"):
        # The suffix names the member missing the definition.
        installed = EAST if case == "repair_config" else LOCAL
        m.steps.append(metadata_indexes.member(installed, "seed", request, ok()))
        before[installed] += 1
        for shard in MEMBERS:
            specs = [metadata_indexes.PRIMARY] + ([RANK] if shard == installed else [])
            rows = Bag([dedicated_auto.ready_index(i) for i in specs])
            query = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
            m.steps.append(metadata_indexes.member(shard, "list", query, placement.cursor(rows, m.database + ".items")))
    for initial in (True, False):
        if not initial and case == "restart":
            for step in owners.reopen():
                m.steps.append(replace(step, preserve=("partitionId",) if step.reopen_before else ()))
            inspect(m, indexes)
        m.steps.append(Step((*routing.WIRE, BUILD, REPORT), request, reports(before if initial else after, after)))
        inspect(m, indexes)
    partitions.catalog(m, intervals)
    partitions.resident(m, intervals)
    partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program(case) for case in CASES if case != "restart"]


def recovery():
    return program("restart")


def setup_client(name):
    c = CatalogClient(name)
    db = "route_" + c.name
    calls = partitions.client_setup(c, db)
    c.catalog.exists = True
    c.create([{"keys": {i.field: 1}, "options": {"name": i.name}} for i in (RANK, LABEL)])
    build = c.calls.pop()
    reply = reports(dict.fromkeys(MEMBERS, 1), dict.fromkeys(MEMBERS, 3))
    c.calls.append(replace(build, expect=replace(build.expect, fields={**build.expect.fields, "reply": reply})))
    c.indexes()
    calls.extend(owners.in_database(c.calls, db, CALL))
    c.calls.clear()
    return c, db, calls


def client():
    c, db, calls = setup_client("owner_indexes_client")
    c.find({}, sort={"_id": 1})
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
