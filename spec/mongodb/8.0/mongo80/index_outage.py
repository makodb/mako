"""Index changes while the private second range owner is stopped."""

from dataclasses import replace

from . import dedicated_auto, index_removal, metadata_indexes, outage, owner_indexes, owners
from . import partitions, placement, replica, routing
from .model import Model
from .terms import Bag, History, OneOf, Step, fail, ok, require


SUITE = "index-outage"
REJECT, AVAILABLE, RETAIN, RECOVER = ("owner_index." + key for key in ("unavailable", "survivor", "retained", "retry"))
LABEL, RANK = owner_indexes.LABEL, owner_indexes.RANK
BASE, BOTH = (LABEL,), (LABEL, RANK)


def listing(m, indexes):
    rows = Bag([dedicated_auto.ready_index(i) for i in (metadata_indexes.PRIMARY, *indexes)])
    return placement.cursor(rows, m.database + "." + m.collection)


def program(*, drop, restore):
    require(type(drop) is bool and type(restore) is bool, "one reviewed index outage")
    name = "index_outage_" + ("drop" if drop else "build") + ("_rejoin" if restore else "")
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=True)

    def build(indexes):
        return {"createIndexes": m.collection, "indexes": [i.specification() for i in indexes], "$db": m.database}

    before = BOTH if drop else BASE
    create = build((RANK,))
    remove = {"dropIndexes": m.collection, "index": RANK.name, "$db": m.database}
    query = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
    initial = owner_indexes.reports(dict.fromkeys(owner_indexes.MEMBERS, 1),
                                    dict.fromkeys(owner_indexes.MEMBERS, 1 + len(before)))
    m.steps.append(Step((*routing.WIRE, owner_indexes.BUILD, owner_indexes.REPORT), build(before), initial))
    owner_indexes.inspect(m, before)
    m.steps.append(owners.DataStep((*routing.WIRE, "storage.flush", "outage.flush"),
                                   {"fsync": 1, "$db": "admin"}, ok()))
    m.steps.append(outage.StopData((*routing.WIRE, REJECT), remove if drop else create, fail()))
    # Either side of local commit is possible when a distributed command fails.
    allowed = OneOf((listing(m, BASE), listing(m, BOTH)))
    m.steps.append(Step((*routing.WIRE, AVAILABLE), query, allowed, on_member=True))
    partitions.issue(m, {"find": m.collection, "filter": {"_id": 20}})
    if restore:
        hello = owners.primary()[1]
        m.steps.append(outage.RestoreData((*hello.rules, "outage.restore"), hello.request, hello.expect,
                                          pending=hello.pending))
        m.steps.append(owners.DataStep((*routing.WIRE, RETAIN), query, listing(m, before)))
        # Restore the full common set before repeating a removal. No assumption
        # that a failed drop can be repeated on an already missing definition.
        m.steps.append(Step((*routing.WIRE, RECOVER), create, ok()))
        owner_indexes.inspect(m, BOTH)
        if drop:
            m.steps.append(Step((*routing.WIRE, index_removal.DROP, "catalog.drop_index"), remove, ok()))
            owner_indexes.inspect(m, BASE)
        partitions.catalog(m, intervals)
        partitions.resident(m, intervals)
        partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    return History(name, m.finish().steps, replica.SHARDS)


def histories(*, restore):
    return [program(drop=drop, restore=restore) for drop in (False, True)]
