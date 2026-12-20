"""Logical BSON sizes and relations among implementation-defined allocations."""

from .model import Model
from .terms import Bind, Contains, Kind, Number, Ref, Step, Total, ok, require


def octets(row):
    """Flat documents with int32 and string values in the statistics profile."""
    size = 5
    for key, value in row.items():
        require(type(key) is str and "\0" not in key, "BSON field name")
        size += 2 + len(key.encode("utf-8"))
        if type(value) is str:
            size += 5 + len(value.encode("utf-8"))
        else:
            require(type(value) is int and -(2**31) <= value < 2**31, "int32 statistics value")
            size += 4
    return size


def sample(key, size):
    doc = {"_id": key, "v": key * 10, "tag": "冬"}
    require(size >= octets(doc), "insufficient space for the row")
    doc["tag"] += "a" * (size - octets(doc))
    return doc


def measurements(rows, scale):
    require(type(scale) in (int, float) and 1 <= scale < 2**31 and rows, "positive scale and documents")
    size = sum(octets(row) for row in rows)
    require(size % int(scale) == 0 and size % len(rows) == 0, "no fractional size rounding")
    return Number(size // int(scale)), Number(size // len(rows))


def allocation(serial, first, second, total, *, exact):
    metric = Kind.NONNEGATIVE_NUMBER
    if not exact:
        return {name: metric for name in (first, second, total)}
    prefix = f"allocated{serial}_"
    return {first: Bind(prefix + first, metric), second: Bind(prefix + second, metric),
            total: Total((Ref(prefix + first), Ref(prefix + second)))}


def collection(m, scale=None):
    require(m.state.catalog.exists, "known collection")
    request = {"collStats": m.collection, "$db": m.database}
    factor = 1 if scale is None else scale
    rows = list(m.state.data.values())
    size, avg = measurements(rows, factor)
    indexes = m.state.catalog.indexes
    rules = ["wire.frame", "wire.body", "stats.bson", "stats.collection"]
    if scale is not None:
        request["scale"] = scale
        rules.append("stats.collection_scale")
    if int(factor) == 1:
        rules.append("stats.total")
    allocated = allocation(len(m.steps), "storageSize", "totalIndexSize", "totalSize", exact=int(factor) == 1)
    reply = ok(ns=m.database + "." + m.collection, size=size, count=Number(len(rows)), capped=False,
               nindexes=Number(len(indexes)), indexSizes={k: Kind.NONNEGATIVE_NUMBER for k in indexes},
               scaleFactor=Number(int(factor)), avgObjSize=avg, **allocated)
    m.steps.append(Step(tuple(rules), request, reply))


def database(m, other=None, *, scale=None, free=None):
    require(other is None or other.database == m.database and other.collection != m.collection
            and not other.steps, "apply any additional collection to this database first")
    targets = (m,) if other is None else (m, other)
    live = [t for t in targets if t.state.catalog.exists]
    rows = [row for t in live for row in t.state.data.values()]
    indexes = sum(len(t.state.catalog.indexes) for t in live)
    request = {"dbStats": 1, "$db": m.database}
    factor = 1 if scale is None else scale
    size, avg = measurements(rows, factor)
    rules = ["wire.frame", "wire.body", "stats.bson", "stats.database"]
    if scale is not None:
        rules.append("stats.database_scale")
        request["scale"] = scale
    if free is not None:
        require(type(free) is int and free in (0, 1), "numeric freeStorage flag")
        request["freeStorage"] = free
    if int(factor) == 1:
        rules.append("stats.total")
    allocated = allocation(len(m.steps), "storageSize", "indexSize", "totalSize", exact=int(factor) == 1)
    available = allocation(len(m.steps), "freeStorageSize", "indexFreeStorageSize", "totalFreeStorageSize",
                           exact=int(factor) == 1)
    rules.append("stats.free" if free else "stats.no_free")
    reply = ok(db=m.database, collections=Number(len(live)), views=Number(0), objects=Number(len(rows)),
               avgObjSize=avg, dataSize=size, scaleFactor=Number(int(factor)), indexes=Number(indexes),
               **allocated, **(available if free else {}))
    if not free:
        reply = Contains(reply.fields, (*reply.absent, *available))
    m.steps.append(Step(tuple(rules), request, reply))


def populate(name):
    m = Model("statistics_" + name, "items", "catalog_stats_" + name)
    m.issue({"insert": m.collection, "documents": [sample(1, 64), sample(2, 128), sample(3, 192)]})
    return m


def histories():
    index = {"name": "by_value", "key": {"v": -1}}
    m = populate("collection")
    collection(m)
    m.issue({"createIndexes": m.collection, "indexes": [index]})
    collection(m, 4.75)
    m.issue({"delete": m.collection, "deletes": [{"q": {"_id": 2}, "limit": 1}]})
    collection(m, 1)
    m.issue({"dropIndexes": m.collection, "index": "by_value"})
    m.issue({"update": m.collection, "updates": [{"q": {"_id": 3}, "u": sample(3, 64)}]})
    collection(m, 4)
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    yield m.finish()

    m = populate("database")
    database(m)
    other = Model("second", "other", m.database)
    other.issue({"insert": other.collection, "documents": [sample(7, 256)]})
    other.issue({"createIndexes": other.collection, "indexes": [index]})
    m.steps.extend(other.steps)
    other.steps.clear()
    database(m, other, free=1)
    database(m, other, scale=4.75, free=0)
    other.issue({"drop": other.collection})
    m.steps.extend(other.steps)
    other.steps.clear()
    database(m, other, scale=4)
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    yield m.finish()
