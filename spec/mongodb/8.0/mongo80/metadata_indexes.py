"""Private, non-concurrent index maintenance across two chunk owners."""

from . import metadata_cluster as catalog
from . import owners, partitions, placement, replica, routing
from .model import Model
from .terms import Bag, Binary, Contains, History, Number, Step, ok, require


SUITE = "metadata-indexes"
PRIMARY = catalog.Index("_id_", "_id")
PLAIN = catalog.Index("labels", "label")
SHORT = catalog.Index("expiry", "reviewed", 600)
LONG = catalog.Index("expiry", "reviewed", 3600)


def member(shard, clause, request, expected):
    require(shard in (routing.SHARD, owners.SHARD), "one of the two owners")
    args = ((*routing.WIRE, "diagnostic." + clause), request, expected)
    return owners.DataStep(*args) if shard == owners.SHARD else Step(*args, on_member=True)


def index_pattern(index):
    spec = index.specification()
    if index.seconds is not None:
        spec["expireAfterSeconds"] = Number(index.seconds, True)
    return Contains(spec)


def diagnostic(m, catalogs, scope="collection", enabled=True):
    db, target = {"cluster": ("admin", 1), "database": (m.database, 1),
                  "collection": (m.database, m.collection)}[scope]
    request = {"checkMetadataConsistency": target, "$db": db}
    if enabled is not None:
        request["checkIndexes"] = enabled
    # This shared model identity never enters the query or an index finding.
    identity = Binary(bytes(16), 4)
    parts = tuple(catalog.Owner(k, identity, tuple(v)) for k, v in catalogs.items())
    snapshot = catalog.Catalog(m.database + "." + m.collection, routing.SHARD, parts, sharded=identity)
    rows = catalog.findings(snapshot, check_indexes=enabled is True)
    rules = (*routing.WIRE, "diagnostic.scope", "diagnostic.index")
    return Step(rules, request, placement.cursor(Bag(rows)))


def program(first, *, mismatch):
    require(first in (routing.SHARD, owners.SHARD) and type(mismatch) is bool, "selected first owner")
    other = owners.SHARD if first == routing.SHARD else routing.SHARD
    name = "metadata_indexes_" + first + ("_ttl" if mismatch else "_missing")
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=True)
    ns = m.database + "." + m.collection
    copies = {shard: {PRIMARY.name: PRIMARY} for shard in (first, other)}

    def listing(shard):
        body = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
        patterns = [index_pattern(index) for index in copies[shard].values()]
        m.steps.append(member(shard, "list", body, placement.cursor(Bag(patterns), ns)))

    def edit(shard, index, *, drop=False):
        require(index != PRIMARY and (index.name in copies[shard]) == drop, "one disposable index transition")
        if drop:
            body = {"dropIndexes": m.collection, "index": index.name}
            del copies[shard][index.name]
        else:
            body = {"createIndexes": m.collection, "indexes": [index.specification()]}
            copies[shard][index.name] = index
        m.steps.append(member(shard, "seed", {**body, "$db": m.database}, ok()))
        listing(shard)

    def check(scope, enabled=True):
        m.steps.append(diagnostic(m, {k: v.values() for k, v in copies.items()}, scope, enabled))

    for shard in copies:
        listing(shard)
    check("collection")
    edit(first, PLAIN)
    if mismatch:
        # The documents have no reviewed field. Neither TTL value can
        # remove an application record while the diagnostics run.
        edit(first, SHORT)
        edit(other, LONG)
    check("collection", None)
    check("database", False)
    for scope in ("collection", "database", "cluster"):
        check(scope)
    edit(other, PLAIN)
    if mismatch:
        check("collection")
        edit(other, LONG, drop=True)
        check("database")
        edit(other, SHORT)
    for scope in ("cluster", "database", "collection"):
        check(scope)
    partitions.resident(m, intervals)
    partitions.catalog(m, intervals)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program(first, mismatch=mismatch) for first in (routing.SHARD, owners.SHARD) for mismatch in (False, True)]
