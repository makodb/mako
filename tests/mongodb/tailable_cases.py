"""Bounded tailable reads, filtered progress, capped eviction and getMore."""
from bson import Decimal128, Int64
from aggregation_replay import capture_cursor_steps, compare_pipeline
from replica_commands_cases import STRICT

DB = "tail_reference"
NAME = "events"


def insert(first, count=1):
    return {"insert": NAME, "documents": [
        {"_id": 101 - i, "n": i, "x": i % 2} for i in range(first, first + count)]}


def reset(rows=4, maximum=8):
    setup = [{"drop": NAME}, {"create": NAME, "capped": True, "size": 16384, "max": maximum}]
    if rows:
        setup.append(insert(1, rows))
    return setup


def find(source=NAME, **options):
    return {"find": source, "tailable": True, **options}


def options():
    for key in ["tailable", "awaitData", "noCursorTimeout", "allowPartialResults", "oplogReplay",
                "showRecordId", "returnKey", "singleBatch"]:
        for i, v in enumerate([True, False, None, 1, 0, Int64(1), Decimal128("1"), 1.5, "", [], {}]):
            yield f"{key}-{i}", {key: v}
    for key in ["tailable", "awaitData", "noCursorTimeout", "allowPartialResults", "oplogReplay",
                "showRecordId", "returnKey"]:
        for v in [True, False]:
            yield f"api-{key}-{v}", {key: v, **STRICT}
    for key in ["sort", "hint"]:
        for i, value in enumerate([None, 1, -1, 0, True, 1.1, -1.1, Decimal128("1"), Decimal128("1.1"),
                                   2, "1", {}, [], {"$meta": "indexKey"}]):
            yield f"natural-{key}-{i}", {key: {"$natural": value}}
        for i, value in enumerate([{"x": 1, "$natural": 1}, {"$natural": 1, "n": 1}]):
            yield f"compound-{key}-{i}", {key: value}
    for i, opt in enumerate([
        {"tailable": False, "awaitData": True}, {"tailable": False, "awaitData": False},
        {"sort": {"n": 1}}, {"sort": {"$natural": 1}}, {"sort": {"$natural": -1}}, {"sort": {}},
        {"sort": {"$natural": 1, "n": 1}}, {"sort": {"$natural": 1.1}},
        {"hint": "x_1"}, {"hint": "_id_"}, {"hint": "unknown"}, {"hint": {"foo": 1}},
        {"hint": {"$natural": 1}}, {"hint": {"$natural": -1}}, {"hint": {"$natural": 0}},
        {"sort": {"$natural": 1}, "hint": "x_1"}, {"sort": {"$natural": 1}, "hint": {"$natural": -1}},
        {"projection": {"_id": 0, "v": "$n"}, "showRecordId": True},
        {"projection": {"x": 1}, "returnKey": True}, {"returnKey": True, "showRecordId": True},
        {"max": {"n": 2}}, {"min": {"n": 2}}, {"min": {"x": 1}, "max": {"n": 3}},
        {"maxTimeMS": 0}, {"maxTimeMS": 5000}, {"maxTimeMS": -1}, {"maxTimeMS": "x"},
        {"apiVersion": "1"}, {"readConcern": {"level": "majority"}}, {"limit": -1}, {"skip": -2},
        {"filter": {"$bad": 1}}, {"filter": {"n": {"$in": []}}},
        {"filter": {"$expr": {"$gt": ["$n", "$$min"]}}, "let": {"min": 2}},
    ]):
        yield f"choice-{i}", opt


def cases():
    for n, source in enumerate(["missing", "ordinary", "v", NAME]):
        setup = [{"create": "ordinary"}, {"create": "v", "viewOn": "ordinary", "pipeline": []}] if n == 0 else []
        if source == NAME:
            setup = reset(0)
        for i, opt in enumerate([{}, {"awaitData": True}, {"batchSize": 0}, {"singleBatch": True},
                                 {"sort": {"n": 1}}, {"sort": {"$natural": 1}}, {"filter": {"_id": 3}},
                                 {"filter": {"n": {"$gt": 2}}, "projection": {"n": 1}, "batchSize": 1, "limit": 2},
                                 {"filter": {"n": {"$in": []}}}, {"hint": "unknown"}, {"tailable": False}]):
            yield f"target-{source}-{i}", setup if i == 0 else [], find(source, **opt), []
    setup = [insert(1, 4), {"createIndexes": NAME, "indexes": [{"name": "x_1", "key": {"x": 1}}]}]
    for i, (name, opt) in enumerate(options()):
        yield name, setup if i == 0 else [], find(**opt), []
    for i, opt in enumerate([
        {}, {"batchSize": 0}, {"batchSize": 1}, {"batchSize": 2}, {"batchSize": 4},
        {"limit": 1}, {"limit": 4}, {"limit": 5}, {"limit": 8, "batchSize": 2}, {"limit": 0, "skip": 2},
        {"skip": 7}, {"skip": 3, "limit": 2}, {"filter": {"x": 1}}, {"filter": {"n": {"$gt": 5}}},
        {"filter": {"_id": 95}}, {"filter": {"_id": {"$lt": 98}}}, {"filter": {"n": {"$in": []}}},
        {"filter": {"$expr": {"$eq": ["$n", 6]}}}, {"sort": {"$natural": 1}}, {"hint": {"$natural": -1}},
        {"hint": "unknown"}, {"showRecordId": True}, {"returnKey": True},
        {"projection": {"_id": 0, "v": {"$add": ["$n", 1]}}},
        {"noCursorTimeout": True}, {"allowPartialResults": True}, {"oplogReplay": True},
    ]):
        for await_data in [False, True]:
            wait = {"maxTimeMS": 0} if await_data else {}
            steps = [([], {"batchSize": 2, **wait}), ([], wait),
                     ([insert(5, 2)], {"batchSize": 1, **wait}), ([insert(7, 2)], wait), ([], wait)]
            yield f"read-{i}-{await_data}", reset(), find(awaitData=await_data, **opt), steps
    for i, options_getmore in enumerate([
        {}, {"batchSize": 0}, {"batchSize": 1}, {"batchSize": -1}, {"maxTimeMS": 0}, {"maxTimeMS": 1},
        {"maxTimeMS": None}, {"maxTimeMS": 0.25}, {"maxTimeMS": "x"}, {"maxTimeMS": -1},
        {"batchSize": None}, {"batchSize": False}, {"batchSize": "abc"}, {"batchSize": Decimal128("1.5")},
        {"batchSize": 1.9}, {"batchSize": -1.8}, {"batchSize": {}}, {"batchSize": 0.5},
        {"maxTimeMS": Int64(2)}, {"maxTimeMS": Decimal128("0")}, {"awaitData": True},
    ]):
        for wait in [False, True]:
            yield f"getmore-{i}-{wait}", [], find(awaitData=wait, batchSize=1), [([], options_getmore)]
    for i, opt in enumerate([
        {}, {"batchSize": 0}, {"batchSize": 1}, {"batchSize": 2}, {"batchSize": 4}, {"batchSize": 5},
        {"skip": 6}, {"limit": 1}, {"limit": 4}, {"filter": {"x": 1}}, {"filter": {"n": 1}},
        {"filter": {"n": -1}}, {"filter": {"n": {"$in": []}}}, {"filter": {"_id": 100}},
        {"showRecordId": True}, {"hint": {"$natural": -1}}, {"projection": {"x": 1}, "batchSize": 2},
    ]):
        for j, changes in enumerate([
            [insert(5)], [insert(5, 2)], [insert(5, 4)], [insert(5, 5)],
            [{"delete": NAME, "deletes": [{"q": {"n": 2}, "limit": 1}]}],
            [{"delete": NAME, "deletes": [{"q": {}, "limit": 0}]}],
            [{"update": NAME, "updates": [{"q": {"n": 2}, "u": {"$set": {"x": -1}}}]}],
            [{"collMod": NAME, "cappedMax": 2}],
        ]):
            steps = [(changes, {}), ([insert(10)], {}), ([], {"batchSize": 1})]
            yield f"roll-{i}-{j}", reset(maximum=4), find(**opt), steps


def capture(address, client):
    with client(address) as connection:
        connection.drop_database(DB)
        try:
            return capture_cursor_steps(address, client, DB, cases())
        finally:
            connection.drop_database(DB)


def tailable_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
