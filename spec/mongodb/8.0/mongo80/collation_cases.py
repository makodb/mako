"""Representative comparisons across the catalog, reads, writes and C operations."""

from .atomic_client import AtomicClient
from .histories import read_all
from .model import Model


def french(strength=1, **options):
    return {"locale": "fr", "strength": strength, **options}


SIMPLE = {"locale": "simple"}
ORDER = {"_id": 1}
SELECT = {"category": "cafe"}


def restaurants():
    return [{"_id": i, "category": word, "status": status}
            for i, word, status in [(1, "café", "Open"), (2, "cafe", "open"), (3, "cafE", "open"),
                                    (4, "café", "Closed"), (5, "tea", "Open")]]


def base(name, default=None, docs=None):
    m = Model("collation_" + name, "words", "catalog_collation_" + name)
    if default:
        m.issue({"create": m.collection, "collation": default})
    m.issue({"insert": m.collection, "documents": restaurants() if docs is None else docs})
    return m


def histories():
    m = base("strength")
    m.issue({"find": m.collection, "sort": ORDER, "filter": {**SELECT, "status": "Open"},
             "collation": french()})
    for mode in [french(1), french(2), french(3), french(1, caseLevel=True), french(2, caseLevel=True), SIMPLE]:
        m.issue({"find": m.collection, "sort": ORDER, "filter": SELECT, "collation": mode})
    m.issue({"find": m.collection, "sort": ORDER, "filter": SELECT})
    yield m.finish()

    m = base("numbers", docs=[{"_id": i, "label": s} for i, s in enumerate(("2", "11", "10", "1", "2"))])
    for flag in (True, False):
        mode = {"locale": "en_US", "numericOrdering": flag}
        m.issue({"find": m.collection, "sort": {"label": 1, "_id": 1}, "collation": mode})
        m.issue({"aggregate": m.collection, "pipeline": [{"$sort": {"label": -1, "_id": 1}}],
                 "collation": mode, "cursor": {}})
    yield m.finish()

    m = base("default", french())
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": False})
    m.issue({"createIndexes": m.collection, "indexes": [{"name": "names", "key": {"category": 1}}]})
    m.issue({"listIndexes": m.collection})
    for opts in ({}, {"collation": SIMPLE}, {"collation": french(2)}):
        m.issue({"find": m.collection, "sort": ORDER, "filter": SELECT, **opts})
        m.issue({"count": m.collection, "query": SELECT, **opts})
        m.issue({"distinct": m.collection, "key": "_id", "query": SELECT, **opts})
        m.issue({"aggregate": m.collection, "cursor": {}, "pipeline": [{"$match": SELECT}, {"$sort": ORDER}],
                 **opts})
    yield m.finish()

    m = base("writes", french())
    m.issue({"update": m.collection, "updates": [
        {"q": SELECT, "u": {"$set": {"broad": True}}, "multi": True},
        {"q": SELECT, "u": {"$set": {"exact": True}}, "multi": True, "collation": SIMPLE},
        {"q": SELECT, "u": {"$set": {"foldCase": True}}, "multi": True, "collation": french(2)}]})
    read_all(m)
    m.issue({"findAndModify": m.collection, "query": SELECT, "sort": {"_id": -1}, "new": True,
             "update": {"$set": {"last": True}}, "collation": french(2)})
    m.issue({"delete": m.collection, "deletes": [{"q": SELECT, "limit": 0, "collation": SIMPLE}]})
    read_all(m)
    m.issue({"delete": m.collection, "deletes": [{"q": SELECT, "limit": 0}]})
    read_all(m)
    yield m.finish()

    for name, default, opts in (("inherited", french(), {}), ("binary", french(), {"collation": SIMPLE}),
                                ("override", None, {"collation": french()})):
        m = base(name, default, [{"_id": 1, "category": "café"}])
        m.issue({"createIndexes": m.collection, "indexes": [
            {"name": "unique_category", "key": {"category": 1}, "unique": True, **opts}]})
        m.issue({"insert": m.collection, "documents": [{"_id": 2, "category": "CAFE"}]})
        read_all(m)
        yield m.finish()

    m = base("build", docs=restaurants()[:3])
    m.issue({"createIndexes": m.collection, "indexes": [
        {"name": "unique_category", "key": {"category": 1}, "unique": True, "collation": french()}]})
    m.issue({"listIndexes": m.collection})
    read_all(m)
    yield m.finish()


def recovery():
    m = base("reopen", french(), [{"_id": 1, "category": "café"}, {"_id": 2, "category": "tea"}])
    m.issue({"createIndexes": m.collection, "indexes": [
        {"name": "unique_category", "key": {"category": 1}, "unique": True}]})
    m.issue({"fsync": 1, "lock": False})
    m.issue({"find": m.collection, "filter": SELECT, "sort": ORDER}, reopen_before=True)
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": False})
    m.issue({"listIndexes": m.collection})
    m.issue({"insert": m.collection, "documents": [{"_id": 3, "category": "CAFE"}]})
    read_all(m)
    return m.finish()


def clients():
    c = AtomicClient("collation")
    c.insert(restaurants(), many=True)
    c.find(SELECT, sort=ORDER, collation=french())
    c.count(SELECT, collation=french(2))
    c.aggregate([{"$match": SELECT}, {"$sort": ORDER}], collation=french(1, caseLevel=True))
    c.update(SELECT, {"$set": {"seen": True}}, many=True, compare=french(2))
    c.find({}, sort=ORDER)
    c.modify("findOneAndUpdate", {"filter": SELECT, "sort": {"_id": -1}, "collation": french(),
                                  "update": {"$set": {"last": True}}, "returnDocument": "After"})
    c.delete(SELECT, many=True, compare=french(1, caseLevel=True))
    c.find({}, sort=ORDER)
    yield c.finish()
