"""Per-statement collations for writes, array filters, upserts and removals."""

from bson import BSON

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from transaction_generic_wire_cases import frame

DB = "collation_writes"
LOCALES = [
    {"locale": "simple"}, {"locale": "en", "strength": 1},
    {"locale": "fr", "strength": 2}, {"locale": "tr", "strength": 2},
    {"locale": "en", "numericOrdering": True}, {"locale": "sv", "strength": 1},
]
WORDS = ["A", "z", "a", "ä", "aa", "á", "i", "I", "İ", "x10", "x2", "x3"]


def reset(name):
    docs = [{"_id": w, "a": w, "i": i, "v": ["a", "A", "ä", "x10", "x2"]}
            for i, w in enumerate(WORDS)]
    return [{"delete": name, "deletes": [{"q": {}, "limit": 0}]},
            {"insert": name, "documents": docs}]


def cases():
    initial = [{"createIndexes": "indexed", "indexes": [{"key": {"a": 1}, "name": "a"}]}]
    for name in ["plain", "indexed"]:
        hints = [{}, {"hint": "_id_"}, {"hint": {"$natural": 1}}]
        if name == "indexed":
            hints.append({"hint": "a"})
        for i, spec in enumerate(LOCALES):
            for j, query in enumerate([
                {"a": "a"}, {"_id": "a"}, {"a": "I"}, {"a": {"$gt": "x2"}},
                {"_id": {"$in": ["A", "x3"]}}, {"$expr": {"$eq": ["$a", "A"]}},
            ]):
                for k, hint in enumerate(hints):
                    tag = f"{name}-{i}-{j}-{k}"
                    args = {"q": query, "collation": spec, **hint}
                    update = {**args, "u": {"$set": {"touched": True}}, "multi": True}
                    yield f"update-{tag}", initial + reset(name), {"update": name, "updates": [update]}
                    initial = []
                    yield f"matched-{tag}", [], {"distinct": name, "key": "i", "query": {"touched": True}}
                    yield f"modify-{tag}", [], {
                        "findAndModify": name, "query": query, "collation": spec, **hint,
                        "sort": {"a": -1, "i": 1}, "new": True, "update": {"$inc": {"i": 1}},
                    }
                    yield f"delete-{tag}", [], {"delete": name, "deletes": [{**args, "limit": 0}]}
                    yield f"remaining-{tag}", [], {"distinct": name, "key": "i"}
    for i, spec in enumerate(LOCALES):
        for j, opts in enumerate([
            {"update": {"$pull": {"v": "A"}}},
            {"update": {"$addToSet": {"v": "á"}}},
            {"update": {"$push": {"v": {"$each": ["x4"], "$sort": 1}}}},
            {"update": {"$set": {"v.$[item]": "yes"}}, "arrayFilters": [{"item": "a"}]},
            {"update": {"$max": {"a": "a"}}}, {"update": {"$min": {"a": "a"}}},
            {"update": [{"$set": {"flag": {"$eq": ["$a", "a"]}}}]},
            {"update": {"$set": {"a": "a"}}, "fields": {"cmp": {"$eq": ["$a", "A"]}}},
            {"update": {"_id": "a", "val": 3}}, {"remove": True},
            {"update": {"$pullAll": {"v": ["A", "x2"]}}},
            {"update": {"$addToSet": {"v": {"$each": ["Á", "Á", "Å", "i", "I"]}}}},
        ]):
            yield f"array-{i}-{j}", reset("plain"), {
                "findAndModify": "plain", "query": {"i": 0}, "collation": spec,
                "new": not opts.get("remove"), **opts,
            }
        for j, value in enumerate(["Á", "a", "new"]):
            yield f"upsert-{i}-{j}", reset("indexed"), {
                "findAndModify": "indexed", "query": {"_id": value}, "upsert": True,
                "new": True, "collation": spec, "update": {"$set": {"hit": True}},
            }
    for j, spec in enumerate([{"locale": "en_GB"}, {"locale": "en", "version": "5"},
                              {"locale": "en", "backwards": True, "strength": 1},
                              {"locale": "en", "strength": 7}, {"locale": "xx"}]):
        query = {"q": {"a": "A"}, "collation": spec}
        yield f"bad-update-{j}", [], {"update": "indexed", "updates": [{**query, "u": {"$inc": {"i": 1}}}]}
        yield f"bad-delete-{j}", [], {"delete": "indexed", "deletes": [{**query, "limit": 1}]}
        yield f"bad-modify-{j}", [], {"findAndModify": "indexed", "collation": spec, "remove": True}
    yield "mixed", reset("plain"), {"update": "plain", "ordered": False, "updates": [
        {"q": {"a": "a"}, "multi": True, "u": {"$inc": {"i": 10}}, "collation": LOCALES[1]},
        {"q": {"a": "a"}, "multi": True, "u": {"$inc": {"i": 20}}},
        {"q": {"a": "A"}, "multi": True, "u": {"$inc": {"i": 30}}, "collation": LOCALES[2]},
    ]}
    yield "mixed-results", [], {"distinct": "plain", "key": "i"}
    yield "validator", [], {"create": "validated", "validator": {"mark": "YES"}}
    yield "validator-insert", [], {"insert": "validated", "documents": [
        {"_id": "A", "mark": "YES"}, {"_id": "a", "mark": "YES"},
    ]}
    for j, change in enumerate([{"mark": "yes"}, {"mark": "YÉS"}, {"_id": "á"}]):
        yield f"validator-update-{j}", [], {"update": "validated", "updates": [
            {"q": {"_id": "á"}, "multi": True, "collation": LOCALES[1], "u": {"$set": change}},
        ]}
        yield f"validator-modify-{j}", [], {
            "findAndModify": "validated", "query": {"_id": "Á"}, "collation": LOCALES[1],
            "update": {"$set": change}, "new": True,
        }
    yield "validator-results", [], {"distinct": "validated", "key": "mark"}
    yield "partial", [], {"createIndexes": "subset", "indexes": [
        {"key": {"key": 1}, "name": "some", "unique": True, "partialFilterExpression": {"mark": "YES"}},
    ]}
    yield "partial-insert", [], {"insert": "subset", "documents": [
        {"_id": 1, "key": "X", "mark": "YES"}, {"_id": 2, "key": "x", "mark": "yes"},
    ]}
    for j, change in enumerate([{"key": "X"}, {"mark": "YES"}, {"key": "x", "mark": "YES"}]):
        yield f"partial-update-{j}", [], {"update": "subset", "updates": [
            {"q": {"mark": "yés", "_id": 2}, "collation": LOCALES[1], "u": {"$set": change}},
        ]}
        yield f"partial-results-{j}", [], {"count": "subset", "hint": "some", "query": {"mark": "YES"}}
    yield "partial-delete", [], {"delete": "subset", "deletes": [
        {"q": {"key": "x", "mark": "yes"}, "collation": LOCALES[1], "limit": 0},
    ]}
    yield "partial-reinsert", [], {"insert": "subset", "documents": [
        {"_id": 3, "key": "x", "mark": "YES"}, {"_id": 4, "key": "X", "mark": "YES"},
    ]}


def wire():
    for i, spec in enumerate(LOCALES):
        command = {
            "bulkWrite": 1, "nsInfo": [{"ns": f"{DB}.plain"}],
            "ops": [
                {"update": 0, "filter": {"a": "a"}, "multi": True, "collation": spec,
                 "updateMods": {"$inc": {"i": 1}}},
                {"update": 0, "filter": {"_id": "I"}, "multi": True, "collation": spec,
                 "updateMods": {"$inc": {"i": 1}}},
                {"delete": 0, "filter": {"_id": "exists"}, "multi": True, "collation": spec},
            ], "$db": "admin",
        }
        yield f"bulk-{i}", frame(BSON.encode(command))


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_commands(address, client, DB, cases())
        return records + capture_wire(address, wire())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_writes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
