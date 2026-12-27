"""Text selectors, writes that move index keys, and pre-update text metadata."""
from pymongo import ReturnDocument
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import KEY
from text_options_cases import rows
from text_query_cases import BY_ID, CASE, LANG, MATCH, RANK, SCORE, SCORED, STRICT, find, query, seed

DB = "native_text_commands"
MARK = {"$inc": {"marked": 1}}
OPTIONS = {
    "plain": None,
    "basic": {},
    "prefix": {"key": {"tag": 1, **KEY}},
    "hidden": {"hidden": True},
    "partial": {"partialFilterExpression": {"tag": 1}},
    "weights": {"key": {**KEY, "body": "text"}, "weights": {"title": 4}},
}
ASC = {"sort": BY_ID}
RANKED = {"sort": RANK}
HINT = {"hint": "search"}


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, opts in OPTIONS.items():
        yield from seed(name, list(rows()), opts)
    for name, pipeline in [("alias", []), ("red", [{"$match": {"category": 1}}])]:
        yield f"view-{name}", [], {"create": name, "viewOn": "basic", "pipeline": pipeline}


def commands():
    for name in ["absent", *OPTIONS, "alias", "red"]:
        for j, filt in enumerate([
            MATCH, {**MATCH, "tag": 1}, query("blue sky -light"), query('"blue sky"'),
            query("Blue", **{CASE: True}), query("blue", **{LANG: "unknown"}),
            {**MATCH, "_id": {"$in": [0, 2, 4, 13]}}, {"$or": [MATCH, {"_id": 9}]},
        ]):
            label = f"{name}-{j}"
            for i, opts in enumerate([{}, {"skip": 1, "limit": 3}, HINT, STRICT]):
                yield f"count-{label}-{i}", [], {"count": name, "query": filt, **opts}
            for i, opts in enumerate([{}, {"key": "tag"}, HINT]):
                yield f"distinct-{label}-{i}", [], {"distinct": name, "key": "_id", "query": filt, **opts}
            if name in ("alias", "red"):
                continue
            for i, opts in enumerate([{}, {"multi": True}, ASC, RANKED, HINT, {"multi": True, **HINT}]):
                yield f"update-{label}-{i}", [], {"update": name, "updates": [{"q": filt, "u": MARK, **opts}]}
            for i, opts in enumerate([
                {}, ASC, RANKED, HINT, {"fields": SCORED, **ASC}, {"fields": SCORED, "new": True, **RANKED},
                {"fields": {"_id": 1, "rank": {"$add": [SCORE, 1]}, "marked": 1}, **ASC},
            ]):
                yield f"modify-{label}-{i}", [], {"findAndModify": name, "query": filt, "update": MARK, **opts}
            yield f"delete-hinted-{label}", [], {"delete": name, "deletes": [{"q": filt, "limit": 0, **HINT}]}
    for name in ["absent", *OPTIONS]:
        for i, filt in enumerate([MATCH, {**MATCH, "tag": 1}, query("sky")]):
            yield f"remove-{name}-{i}", [], {"findAndModify": name, "query": filt, "remove": True,
                                             "fields": SCORED, **RANKED}
            yield f"delete-{name}-{i}", [], {"delete": name, "deletes": [{"q": filt, "limit": int(i < 2)}]}
            yield f"remain-{name}-{i}", [], {"distinct": name, "key": "_id"}


def changes():
    for name, opts in [("changed", {}), ("multi", {}), ("compound", OPTIONS["prefix"])]:
        yield from seed(name, list(rows()), opts)
        filt = {**MATCH, "tag": 1}
        for i, (field, value) in enumerate([("title", "ocean"), ("title", "blue blue"), ("tag", 0)]):
            change = {"$set": {field: value}, "$inc": {"seen": 1}}
            if name == "multi":
                yield f"change-{name}-{i}", [], {"update": name, "updates": [{"q": filt, "u": change, "multi": True}]}
            else:
                yield f"change-{name}-{i}", [], {"findAndModify": name, "query": filt, "update": change,
                                                 "new": True, "fields": {"rank": SCORE}, **RANKED}
            yield f"reindex-{name}-{i}", [], {"distinct": name, "key": "_id", "query": filt}
        for i, multi in enumerate([False, True]):
            yield f"upsert-{name}-{i}", [], {"update": name, "updates": [{
                "q": {**filt, "_id": 980 + i}, "u": {"$set": {"title": "blue"}}, "multi": multi, "upsert": True,
            }]}
        yield f"new-{name}", [], {"findAndModify": name, "query": {**filt, "_id": 999},
                                  "update": {"$set": {"title": "blue"}}, "fields": {"rank": SCORE},
                                  "new": True, "upsert": True}


def results():
    for name in [*OPTIONS, "changed", "multi", "compound"]:
        yield f"all-{name}", {"find": name, **ASC}, []
        yield f"scored-{name}", find(name, {**MATCH, "tag": 1}, projection=SCORED, **RANKED), []


def capture(address, client):
    records = (capture_commands(address, client, DB, setup())
               + capture_commands(address, client, DB, commands())
               + capture_commands(address, client, DB, changes())
               + capture_pipeline(address, client, DB, [], results()))
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_commands_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as conn:
            books = conn[DB].books
            try:
                books.insert_many([
                    {"_id": 1, "title": "Blue blue", "body": "sky"},
                    {"_id": 2, "title": "café", "body": "Blue lakes"},
                    {"_id": 3, "title": "blue", "body": "blue sky"},
                    {"_id": 4, "title": "river"},
                ])
                books.create_index([("title", "text"), ("body", "text")], name="search", weights={"title": 2})
                rank = list(RANK.items())
                expected = [{"_id": 1, "score": 3.0}, {"_id": 3, "score": 2.95}, {"_id": 2, "score": .75}]
                assert list(books.find(MATCH, SCORED).sort(rank).batch_size(1)) == expected
                pipeline = [{"$match": MATCH}, {"$sort": RANK}, {"$project": SCORED}]
                assert list(books.aggregate(pipeline, batchSize=1)) == expected
                assert books.find_one(query('"blue sky"'))["_id"] == 3
                assert books.find_one(query("CAFE"))["_id"] == 2
                with client(address, server_api=ServerApi("1", strict=True)) as strict:
                    try:
                        strict[DB].books.find_one(MATCH)
                    except OperationFailure as error:
                        assert error.code == 291
                    else:
                        raise AssertionError("strict API v1 selected a text index")
                updated = books.find_one_and_update(
                    MATCH, {"$set": {"title": "new moon"}}, sort=rank,
                    projection=SCORED, return_document=ReturnDocument.AFTER,
                )
                assert updated == expected[0]
                assert books.count_documents(MATCH) == 2
                assert books.distinct("_id", MATCH) == [2, 3]
                assert books.find_one_and_delete(MATCH, sort=rank)["_id"] == 3
                assert books.delete_many(MATCH).deleted_count == 1
                books.drop_index("search")
                try:
                    books.find_one(MATCH)
                except OperationFailure as error:
                    assert error.code == 27
                else:
                    raise AssertionError("text query succeeded after dropping its index")
            finally:
                conn.drop_database(DB)
    return checks + 11
