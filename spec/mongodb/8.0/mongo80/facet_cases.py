"""Array expansion and independent branches of read-only pipelines."""

from .aggregate_cases import run
from .client import Client
from .model import Model


def samples():
    return [{"_id": 1, "key": 4, "items": [2, 3, 2]}, {"_id": 2, "key": 4, "items": []},
            {"_id": 3, "key": 3, "items": None}, {"_id": 4, "key": 3, "items": "one"},
            {"_id": 5, "key": 3}, {"_id": 6, "key": 5, "items": [None, [1, 2]]}]


def ordered():
    return [{"_id": 1, "items": [3, 2, 3]}, {"_id": 2, "items": [8, 9]}]


def numbered():
    return [{"$unwind": {"path": "$items", "includeArrayIndex": "i"}},
            {"$sort": {"_id": 1, "i": -1}}]


def branches():
    return [{"$sort": {"_id": 1}}, {"$facet": {
        "small": [{"$match": {"_id": {"$lt": 4}}}, {"$project": {"key": 1}}, {"$limit": 2}],
        "all": [{"$count": "n"}],
        "expanded": [{"$unwind": {"path": "$items", "preserveNullAndEmptyArrays": True}}, {"$count": "n"}],
        "groups": [{"$group": {"_id": "$key", "n": {"$sum": 1}}}],
        "missing": [{"$match": {"_id": 99}}, {"$count": "n"}],
    }}]


def histories():
    yield run("unwind", samples(), [
        [{"$unwind": "$items"}],
        [{"$unwind": {"path": "$items", "preserveNullAndEmptyArrays": False}}],
        [{"$unwind": {"path": "$items", "preserveNullAndEmptyArrays": True,
                      "includeArrayIndex": "i"}}],
        [{"$unwind": {"path": "$items", "includeArrayIndex": "i"}}],
    ])
    nested = [{"_id": 1, "info": {"a": [5, 6], "v": 3}}, {"_id": 2, "info": {"a": [], "v": 5}},
              {"_id": 3, "info": {"a": None}}, {"_id": 4, "info": {"v": 5}}, {"_id": 5}]
    yield run("nested", nested, [
        [{"$unwind": {"path": "$info.a", "includeArrayIndex": "idx", "preserveNullAndEmptyArrays": True}}],
        [{"$unwind": "$info.a"}, {"$group": {"_id": "$info.v", "total": {"$sum": "$info.a"}}}],
    ])
    m = Model("aggregate-indexed", "elements")
    m.issue({"insert": "elements", "documents": ordered()})
    handle = m.issue({"aggregate": "elements", "pipeline": numbered(), "cursor": {"batchSize": 2}})
    m.issue({"getMore": handle, "collection": "elements", "batchSize": 7})
    m.issue({"find": "elements", "sort": {"_id": 1}})
    yield m.finish()

    yield run("facet", samples(), [
        branches(),
        [*branches(), {"$unwind": "$small"}, {"$project": {"key": "$small.key", "row": "$small._id"}},
         {"$sort": {"row": -1}}],
        [{"$match": {"_id": 99}}, *branches()],
        [{"$facet": {"expanded": [{"$unwind": "$items"}], "input": []}}],
    ])
    m = Model("aggregate-facet-variables", "local")
    m.issue({"insert": "local", "documents": samples()})
    m.issue({"aggregate": "local", "cursor": {}, "let": {"min": 4}, "pipeline": [{"$facet": {
        "keys": [{"$match": {"$expr": {"$gte": ["$key", "$$min"]}}}, {"$count": "n"}],
        "count": [{"$count": "total"}]}}]})
    yield m.finish()

    m = Model("aggregate-facet-forbidden", "items", "catalog_facet_guard")
    m.issue({"insert": "items", "documents": samples()})
    for step in ({"$facet": {"x": []}}, {"$out": "sink"}, {"$merge": "sink"},
                 {"$collStats": {"count": {}}}, {"$indexStats": {}}):
        m.issue({"aggregate": "items", "cursor": {}, "pipeline": [
            {"$facet": {"legal": [{"$count": "n"}], "blocked": [step]}}]})
        m.issue({"listCollections": 1, "filter": {"name": "sink"}, "nameOnly": True})
    m.issue({"find": "items", "sort": {"_id": 1}})
    yield m.finish()


def clients():
    c = Client("unwind_indices")
    c.insert(ordered(), many=True)
    c.aggregate(numbered(), batchSize=2)
    yield c.finish()

    c = Client("facets")
    c.insert(samples(), many=True)
    c.aggregate(branches(), wrapped=True)
    c.find({}, sort={"_id": 1})
    yield c.finish()
