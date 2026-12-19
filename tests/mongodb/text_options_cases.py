"""Text access paths, prefix equalities, metadata projections and result ordering."""
from bson import Int64, Regex

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import KEY, TEXT, WILD
from text_query_cases import BY_ID, CASE, LANG, MATCH, RANK, SCORE, SCORED, STRICT, find, query, seed

DB = "native_text_options"


def sources():
    yield "plain", None
    yield "basic", {}
    yield "hidden", {"hidden": True}
    yield "sparse", {"sparse": True}
    yield "prefix", {"key": {"tag": 1, **KEY}}
    yield "descending", {"key": {"tag": -1, **KEY}}
    yield "suffix", {"key": {**KEY, "tag": 1}}
    yield "compound", {"key": {"tag": -1, "category": 1, **KEY, "body": TEXT, "t": -1}}
    yield "wild", {"key": {"tag": 1, WILD: TEXT}, "weights": {"body": 3}}
    yield "partial", {"partialFilterExpression": {"tag": 1}}
    yield "partial_prefix", {"key": {"category": 1, **KEY}, "partialFilterExpression": {"tag": 1}}
    yield "locale", {"default_language": "fr"}
    yield "deep", {"key": {"info.tag": 1, **KEY}}
    yield "weights", {"key": {**KEY, "body": TEXT}, "weights": {"title": 3, "body": 8}}


def rows():
    for i, (tag, title, body) in enumerate([
        (0, "blue", "sky"), (1, "blue", "blue"), (1, "blue sky", "red blue"), (1, "sky blue", "sky"),
        (1, "red", "blue"), (2, "blue sky", "yellow"), (1, "Blue blue", None), (1., "blue", "pink"),
        (None, "blue", "blue"), (3, "red", "red"), ({"a": 1}, "blue light", "red"),
        ("blue", "light sky", "green"), (True, "blue", "pink sky"), (Int64(1), "blue blue blue", "blue"),
    ]):
        yield {"_id": i, "tag": tag, "info": {"tag": tag}, "category": i % 2, "t": 50 - i,
               "title": title, "body": body, "score": -1}
    yield {"_id": 14, "category": 1, "title": "blue sky", "score": 9}


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, opts in sources():
        yield from seed(name, list(rows()), opts)
    yield "secondary", [], {"createIndexes": "basic", "indexes": [{"key": {"category": 1}, "name": "cat"}]}


def predicates():
    yield MATCH
    for value in [1, 0, 2, True, "blue", 1., None, {"$eq": 1}, {"$gt": 0}, {"$in": [1]}, {"$in": [0, 1]},
                  {"$ne": 2}, {"$exists": True}, {"$type": "number"}, Regex("bl"), [1], {"a": 1}]:
        yield {**MATCH, "tag": value}
        yield {"tag": value, "category": 1, **MATCH}
    yield {**MATCH, "info.tag": 1}
    yield {**MATCH, "category": 1}
    yield {"$and": [MATCH, {"tag": 1}, {"category": 1}]}
    yield {"$and": [{"tag": 1}, {"$and": [MATCH, {"category": 1}]}]}
    yield {"$and": [MATCH, {"tag": 1}, {"tag": 2}]}
    yield {"$and": [MATCH, {"tag": {"$gt": 0}}, {"tag": 1}]}
    yield {"$or": [MATCH, {"category": 0}]}
    yield {"$or": [{**MATCH, "tag": 1}, {"_id": 3}]}
    yield {"$or": [{"_id": 0}, MATCH], "tag": 1}
    yield {"$or": [MATCH, {"title": "red"}]}
    yield {**MATCH, "tag": 1, "$or": [{"_id": 1}, {"title": "blue"}]}
    yield {**MATCH, "$expr": {"$eq": ["$tag", 1]}}
    yield {**MATCH, "tag": {"$in": []}}
    yield query("lumière", **{LANG: "fr", CASE: True})
    yield query("blue", **{LANG: "bad"})


def queries():
    for name, _ in sources():
        for i, predicate in enumerate(predicates()):
            yield f"predicate-{name}-{i}", find(name, predicate, projection=SCORED, sort=BY_ID), []
        for i, options in enumerate([{"hint": "search"}, {"hint": {"$natural": -1}}, {"sort": {"$natural": 1}},
                                     {"sort": RANK, **STRICT}, {"projection": SCORED, **STRICT}, STRICT,
                                     {"sort": RANK, "batchSize": 0, "limit": 3}, {"batchSize": 1, "skip": 1, "limit": 2}]):
            yield f"options-{name}-{i}", find(name, {**MATCH, "category": 1, "tag": 1}, **options), []
    for name in ["basic", "weights"]:
        for i, projection in enumerate([
            SCORED, {"score": SCORE}, {"score": SCORE, "title": 1}, {"score": SCORE, "title": 0},
            {"_id": 0, "score": SCORE}, {"value": SCORE}, {"title": SCORE}, {"_id": SCORE},
            {"nested.value": SCORE, "tag": 1}, {"score": SCORE, "second": SCORE}, {"score": 1, "other": SCORE},
            {"score": {"$add": [SCORE, 1]}}, {"score": {"$multiply": [SCORE, 2]}},
            {"score": {"$round": [SCORE, 2]}}, {"score": {"$type": SCORE}}, {"_id": 0, "res": [SCORE]},
            {"score": {"$meta": "textScore", "extra": True}}, {"score": {"$meta": "wrong"}},
        ]):
            for j, pred in enumerate([{}, query("blue sky"), {"$or": [MATCH, {"_id": 9}]}]):
                yield f"proj-{name}-{i}-{j}", find(name, pred, projection=projection, sort=BY_ID), []
        for i, sort in enumerate([RANK, {"score": SCORE, "_id": 1}, {"category": -1, "s": SCORE, "_id": -1},
                                  {"x": SCORE, "s": SCORE, "_id": -1}, {"_id": SCORE, "t": 1},
                                  {"s": {"$meta": "textScore", "x": 1}}, {"s": {"$meta": "wrong"}},
                                  {"s": {"$meta": 1}}, {"$natural": 1}]):
            for j, pred in enumerate([{}, query("blue sky"), {"$or": [MATCH, {"_id": 9}]}]):
                yield f"sort-{name}-{i}-{j}", find(name, pred, projection=SCORED if j else BY_ID, sort=sort), []


def capture(address, client):
    records = capture_commands(address, client, DB, setup())
    records += capture_pipeline(address, client, DB, [], queries())
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_options_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
