"""Locale ordering and equality across query and aggregation cursor batches."""

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "collation_reads"
WORDS = [
    "A", "a", "ä", "á", "Å", "aB", "ab", "a-b", "a b", "ab ", "A\0b",
    "café", "cafe", "CAFE", "cafe\u0301", "côte", "coté", "côté", "cote",
    "d01", "d1", "d2", "d10", "d12", "I", "i", "İ", "ı", "M", "m",
    "Åre", "Ö", "o", "oe", "Œ", "ß", "ss", "z", "Z", "東京", "とうきょう",
]
OPTIONS = [
    {"locale": "simple"},
    *[{"locale": "en", "strength": strength} for strength in range(1, 6)],
    {"locale": "en", "numericOrdering": True},
    {"locale": "en", "caseFirst": "upper"},
    {"locale": "en", "caseLevel": True, "strength": 1, "caseFirst": "lower"},
    {"locale": "en", "alternate": "shifted"},
    {"locale": "en", "alternate": "shifted", "maxVariable": "space"},
    {"locale": "fr_CA", "normalization": True, "strength": 2},
    {"locale": "fr", "backwards": False, "strength": 2},
    *[{"locale": name, "strength": 2} for name in (
        "de@collation=phonebook", "tr", "es", "zh", "sv", "da", "ja", "he",
    )],
]


def setup():
    def docs(string_ids):
        return [{"_id": x if string_ids else i, "a": x, "x": {"v": x}, "v": [x],
                 "n": i, "b": WORDS[(i + 1) % len(WORDS)]} for i, x in enumerate(WORDS)]

    yield {"insert": "c", "documents": docs(False)}
    yield {"create": "identity_view", "viewOn": "c", "pipeline": []}
    yield {"insert": "strings", "documents": docs(True)}
    yield {"insert": "indexed", "documents": docs(False)}
    yield {"createIndexes": "indexed", "indexes": [{"name": "a", "key": {"a": 1}}]}


def cases():
    for i, spec in enumerate(OPTIONS):
        for j, condition in enumerate([
            "a", "café", "D1", "I", "aB", {"$in": ["a", "A", "D1", "ss", "o"]},
            {"$gte": "a", "$lt": "d2"}, {"$regex": "^a"}, {"$ne": "cafe"},
        ]):
            yield f"predicate-{i}-{j}", {
                "find": "c", "filter": {"a": condition}, "projection": {"a": 1},
                "collation": spec, "sort": {"a": 1, "_id": 1}, "batchSize": 3,
            }, []
        for j, query in enumerate([
            {"x": {"v": "a"}}, {"v": ["a"]}, {"v": "a"}, {"v": {"$all": ["A"]}},
            {"x.v": {"$gt": "d1"}}, {"$or": [{"a": "i"}, {"a": "A"}]},
            {"$expr": {"$eq": ["$a", "a"]}}, {"$expr": {"$eq": ["$a", "$b"]}},
        ]):
            yield f"compare-{i}-{j}", {
                "find": "c", "filter": query, "projection": {"a": 1}, "collation": spec,
                "batchSize": 0,
            }, []
        for j, sort in enumerate([
            {"a": 1, "_id": 1}, {"a": -1, "n": -1}, {"v": 1, "n": 1}, {"x": 1, "_id": 1},
        ]):
            yield f"ordered-{i}-{j}", {
                "find": "c", "projection": {"_id": 1}, "sort": sort, "collation": spec,
                "batchSize": 5,
            }, []
        for j, pipeline in enumerate([
            [{"$match": {"a": {"$in": ["a", "cafe", "oe", "d1"]}}}, {"$project": {"a": 1}}],
            [{"$project": {"eq": {"$eq": ["$a", "$b"]}, "order": {"$cmp": ["$a", "I"]},
                           "v": {"$in": ["a", "$v"]}, "t": {"$strcasecmp": ["$b", "a"]}}}],
            [{"$sort": {"a": -1, "n": 1}}, {"$project": {"a": 1}}, {"$limit": 15}],
            [{"$sort": {"x": 1, "n": 1}}, {"$skip": 3}, {"$project": {"_id": 1}}],
            [{"$group": {"_id": "$a", "n": {"$min": "$n"}, "s": {"$addToSet": "$a"},
                          "count": {"$sum": 1}}}, {"$sort": {"n": 1}}],
            [{"$group": {"_id": "$x", "n": {"$min": "$n"}, "first": {"$first": "$a"}}},
             {"$sort": {"n": 1}}],
            [{"$group": {"_id": "$v", "n": {"$min": "$n"}, "values": {"$push": "$a"}}},
             {"$sort": {"n": 1}}],
            [{"$group": {"_id": None, "least": {"$min": "$a"}, "greatest": {"$max": "$a"},
                          "all": {"$push": "$a"}}},
             {"$project": {"least": 1, "greatest": 1, "count": {"$size": {"$setUnion": ["$all", []]}}}}],
        ]):
            yield f"aggregation-{i}-{j}", aggregate(pipeline, 4, "c", collation=spec), []
    for i, spec in enumerate(OPTIONS[:9]):
        yield f"view-find-{i}", {"find": "identity_view", "collation": spec, "limit": 1}, []
        yield f"view-aggregate-{i}", aggregate([{"$limit": 1}], 1, "identity_view", collation=spec), []
        for j, opts in enumerate([{}, {"hint": "_id_"}]):
            yield f"id-order-{i}-{j}", {
                "find": "strings", "sort": {"_id": 1}, "batchSize": 4, "projection": {"n": 1},
                "collation": spec, **opts,
            }, []
            yield f"id-order-pipe-{i}-{j}", aggregate(
                [{"$sort": {"_id": 1}}, {"$project": {"n": 1}}], 4, "strings", collation=spec, **opts), []
        for name, field, idx in [("strings", "_id", "_id_"), ("indexed", "a", "a")]:
            for j, pattern in enumerate(["a", {"$gt": "A", "$lt": "m"}, {"$in": ["cafe", "A"]}]):
                for k, hint in enumerate([{}, {"hint": idx}, {"hint": {"$natural": -1}}]):
                    query = {field: pattern}
                    order = {field: 1, "n": 1}
                    yield f"index-{name}-{i}-{j}-{k}", {
                        "find": name, "filter": query, "projection": {"n": 1}, "sort": order,
                        "batchSize": 3, "collation": spec, **hint,
                    }, []
                    yield f"pipeline-{name}-{i}-{j}-{k}", aggregate(
                        [{"$match": query}, {"$sort": order}, {"$project": {"n": 1}}],
                        3, name, collation=spec, **hint), []
    # ICU bytes in a BSON string need not be valid UTF-8. Cover those
    # keys separately through a raw BSON response.
    for i, spec in enumerate(OPTIONS[:3]):
        for j, keys in enumerate([{"a": 1, "n": 1}, {"a": -1}]):
            query = {"n": {"$lte": 1}}
            project = {"sk": {"$meta": "sortKey"}, "a": 1}
            yield f"sort-key-{i}-{j}", {
                "find": "c", "filter": query, "sort": keys, "projection": project,
                "batchSize": 1, "collation": spec,
            }, []
            yield f"sort-metadata-{i}-{j}", aggregate(
                [{"$match": query}, {"$sort": keys}, {"$project": project}],
                1, "c", collation=spec), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
