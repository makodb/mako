"""Foreign collections use the outer query ordering. Referenced views must agree."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK, index
from collation_views_cases import locale, view
from collation_view_reads_cases import DOCS

DB = "collation_joins"
SWEDISH = {"locale": "sv", "strength": 1}
SOURCES = ["binary", "words", "local", "local_view", "empty"]
FOREIGN = ["plain", "indexed", "swedish", "binary_view", "word_view", "computed"]


def setup():
    for name, spec in [("binary", None), ("words", WEAK), ("local", SWEDISH),
                       ("plain", None), ("indexed", WEAK), ("swedish", SWEDISH)]:
        yield {"create": name, **locale(spec)}
        yield {"insert": name, "documents": DOCS}
        if name == "indexed":
            yield index(name)
        if name == "swedish":
            yield index(name, collation=SIMPLE)
    yield view("local_view", "plain", WEAK, [{"$match": {"a": "a"}}])
    yield view("binary_view", "indexed", SIMPLE)
    yield view("word_view", "plain", WEAK)
    yield view("computed", "indexed", WEAK, [{"$set": {"a": "$_id"}}])


def lookup(name, local, foreign, **opts):
    return {"$lookup": {"from": name, "localField": local, "foreignField": foreign, "as": "hits", **opts}}


def pipelines(name):
    yield [lookup(name, "a", "_id")]
    yield [lookup(name, "a", "a")]
    yield [lookup(name, "_id", "a", pipeline=[{"$sort": {"_id": 1}}])]
    yield [{"$lookup": {"from": name, "let": {"v": "$a"}, "pipeline": [
        {"$match": {"$expr": {"$eq": ["$_id", "$$v"]}}}], "as": "hits"}}]
    yield [{"$unionWith": {"coll": name, "pipeline": [{"$sort": {"_id": 1}}]}}]
    yield [{"$unionWith": {"coll": name, "pipeline": [{"$match": {"_id": "a"}}]}}]
    yield [{"$graphLookup": {"from": name, "startWith": "$a", "connectFromField": "a",
                            "connectToField": "_id", "maxDepth": 0, "as": "hits"}}]
    yield [{"$facet": {"f": [lookup(name, "a", "_id")]}}]
    yield [lookup(name, "a", "_id"), {"$unwind": "$hits"}]


def reads():
    for name in [*SOURCES, "documents", "empty_documents"]:
        for target in FOREIGN:
            for i, pipeline in enumerate(pipelines(target)):
                for j, spec in enumerate([None, SIMPLE, WEAK, SWEDISH]):
                    label = f"{name}-{target}-{i}-{j}"
                    if name.endswith("documents"):
                        docs = DOCS[:3] if name == "documents" else []
                        command = aggregate([{"$documents": docs}, *pipeline], 2, 1, **locale(spec))
                    else:
                        command = aggregate(pipeline, 2, name, **locale(spec))
                    yield label, command, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), reads())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_joins_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
