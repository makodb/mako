"""Default versus explicitly requested order for collection reads and writes."""
from bson import Regex

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import index, SIMPLE, WEAK
from validate_cases import normalize as normalize_validate

DB = "collation_defaults"
DEFAULTS = [
    WEAK, {"locale": "en", "strength": 1, "numericOrdering": True},
    {"locale": "sv", "strength": 1}, {"locale": "tr", "strength": 2},
    {"locale": "fr_CA", "strength": 2}, {"locale": "da", "strength": 1},
]
IDS = ["z", "A2", "a10", "Ä", "m", "i", "È", "B", "ab", "ß", "yo", "foo"]
VALUES = ["z", "a", "A", "á", "i", "I", "x2", "x10", "Z", "e", "é", "a"]
DOCS = [{"_id": key, "a": a, "n": i} for i, (key, a) in enumerate(zip(IDS, VALUES, strict=True))]
QUERIES = [
    {"_id": "ä"}, {"_id": "a02"}, {"_id": "Z"}, {"_id": {"$gte": "B"}},
    {"_id": {"$in": ["Z", "I", "A2", "a02"]}}, {"_id": Regex("^a")},
    {"a": "a"}, {"a": "I"}, {"a": {"$in": ["é", "x02"]}}, {"a": {"$gte": "x2"}},
    {"$expr": {"$eq": ["$_id", "A"]}}, {"$expr": {"$eq": ["$a", "A"]}},
]


def setup():
    for i, spec in enumerate(DEFAULTS):
        for suffix in ["", "_index"]:
            name = f"c{i}{suffix}"
            yield {"create": name, "collation": spec}
            if suffix:
                yield index(name, name="inherited")
                yield index(name, name="bytes", collation=SIMPLE)
            yield {"insert": name, "documents": DOCS}


def requests():
    for i, spec in enumerate(DEFAULTS):
        for suffix in ["", "_index"]:
            name = f"c{i}{suffix}"
            for j, opts in enumerate([{}, {"collation": {}}, {"collation": spec},
                                      {"collation": SIMPLE}, {"collation": WEAK}]):
                if j == 4 and spec == WEAK:
                    continue
                yield f"{name}-{j}", name, opts


def reads():
    for label, name, opts in requests():
        for j, query in enumerate(QUERIES):
            yield f"query-{label}-{j}", {
                "find": name, "filter": query, "projection": {"_id": 1},
                "sort": {"n": 1}, "batchSize": 3, **opts,
            }, []
        hints = [{}, {"hint": "_id_"}, {"hint": {"$natural": 1}}]
        if name.endswith("_index"):
            hints.extend([{"hint": "inherited"}, {"hint": "bytes"}])
        for j, hint in enumerate(hints):
            for k, sort in enumerate([{"_id": 1}, {"_id": -1}, {"a": 1, "n": -1}]):
                yield f"sort-{label}-{j}-{k}", {"find": name, "sort": sort,
                     "projection": {"_id": 1}, "batchSize": 3, **opts, **hint}, []
        for j, stages in enumerate([
            [{"$match": {"a": "a"}}, {"$sort": {"_id": 1}}],
            [{"$match": {"_id": {"$in": ["A", "Z", "I"]}}}, {"$sort": {"_id": -1}}],
            [{"$group": {"_id": "$a", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
            [{"$sort": {"_id": 1}}, {"$project": {"flag": {"$eq": ["$a", "A"]}}}],
        ]):
            yield f"aggregate-{label}-{j}", aggregate(stages, 3, name, **opts), []


def commands():
    for label, name, opts in requests():
        for j, query in enumerate(QUERIES):
            yield f"count-{label}-{j}", [], {"count": name, "query": query, **opts}
        for j, key in enumerate(["_id", "a"]):
            yield f"distinct-{label}-{j}", [], {"distinct": name, "key": key, **opts}
        yield f"update-{label}", [], {"update": name, "updates": [
            {"q": {"a": "a"}, "multi": True, "u": {"$set": {"seen": label}}, **opts},
        ]}
        yield f"modify-{label}", [], {"findAndModify": name, "query": {"_id": "Ä"},
            "new": True, "update": [{"$set": {"flag": {"$eq": ["$a", "a"]}}}], **opts}
        yield f"upsert-{label}", [], {"findAndModify": name, "query": {"_id": "Z"},
            "new": True, "upsert": True, "update": {"$set": {"q": label}}, **opts}
        yield f"delete-{label}", [], {"delete": name, "deletes": [
            {"q": {"_id": "Ä", "n": -1}, "limit": 1, **opts},
        ]}
    for i in range(len(DEFAULTS)):
        for suffix in ["", "_index"]:
            name = f"c{i}{suffix}"
            yield f"integrity-{name}", [], {"validate": name}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_pipeline(address, client, DB, list(setup()), reads())
        return records + capture_commands(address, client, DB, commands(), normalize=normalize_validate)
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_defaults_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
