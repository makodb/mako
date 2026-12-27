"""Explain validation, execution failures, upserts and nested write options."""
from aggregation_replay import capture_commands, compare_pipeline
from collation_indexes_cases import WEAK
from explain_count_cases import prepare, SCHEMAS
from explain_writes_cases import delete, modify, update
from text_explain_cases import normalize

DB = "explain_write_options"


def invalid(name):
    for one in [delete(name, {}), update(name, {})]:
        kind, key = one
        op, = one[key]
        yield {kind: name}
        for value in [None, "wrong", [], [op, op], [False], [{}], [{"q": 1}], [{**op, "extra": 2}]]:
            yield {kind: name, key: value}
    for opts in [{"multi": True, "sort": {"n": 1}}, {"sort": 1}, {"sort": {"n": 0}},
                 {"multi": "false"}, {"upsert": "true"}, {"arrayFilters": 2}, {"arrayFilters": [{}]},
                 {"hint": None}, {"hint": False}, {"hint": {"$natural": 2}}, {"collation": "en"},
                 {"collation": {"locale": "en", "strength": 12}}, {"c": {"f": 1}}]:
        yield update(name, {"k": 1}, **opts)
    for limit in [None, "x", False, 2, -1, 1.5]:
        yield delete(name, {}, limit)
    for opts in [{}, {"remove": 1, "new": True}, {"remove": True, "upsert": True},
                 {"remove": True, "update": {}}, {"update": 1}, {"update": {}, "fields": 1},
                 {"query": 1, "remove": True}, {"remove": 1, "sort": {"n": "x"}},
                 {"remove": 1, "fields": {"n": 1, "k": 0}}, {"update": {}, "hint": 1}]:
        yield {"findAndModify": name, **opts}
    for verb in [update, delete, modify]:
        for q in [{"$bad": 1}, {"n": {"$wrong": 0}}]:
            yield verb(name, q)


def requests(name):
    for i, body in enumerate(invalid(name)):
        yield f"invalid-{i}", body
    for i, q in enumerate([{"_id": 2}, {"k": 1}, {"n": 555}, {"_id": 999}]):
        for j, value in enumerate([
            {"$unknown": {"n": 1}}, {"$inc": {"x": 2}}, {"$set": {"_id": 1}}, {"$inc": {"n": 0}},
            {"$set": {"n": 1}, "$unset": {"n": 1}}, {"$set": {"x.$": 99}},
            [{"$invalid": {"n": 2}}], [{"$set": {"n": {"$divide": [1, 0]}}}],
            {"$setOnInsert": {"created": True}}, {"$currentDate": {"when": {"$type": "timestamp"}}},
            {"newField": 1}, {"_id": 2, "n": 22},
        ]):
            for k, request in enumerate([update(name, q, value), modify(name, q, value, new=True),
                                         update(name, q, value, multi=True, upsert=True)]):
                yield f"change-{i}-{j}-{k}", request
    for i, body in enumerate([update(name, {}), delete(name, {}), modify(name, {}), modify(name, {}, None)]):
        for j, opts in enumerate([{"comment": "inspect"}, {"writeConcern": {"w": 1}}, {"maxTimeMS": 60000},
                                  {"ordered": False}, {"readConcern": {"level": "local"}}, {"let": {"k": 1}},
                                  {"bypassDocumentValidation": True}, {"unknown": 2}]):
            yield f"metadata-{i}-{j}", {**body, **opts}
    for i, q in enumerate([{"k": 1}, {"_id": "a"}, {"n": {"$gt": 8}}]):
        for j, body in enumerate([
            update(name, q, collation=WEAK), delete(name, q, collation=WEAK), modify(name, q, collation=WEAK),
            modify(name, q, fields={"n": 1}, new=True, upsert=True, sort={"n": -1}),
            modify(name, q, {"$set": {"x.$[a]": 99}}, arrayFilters=[{"a": 2}], new=True),
            {"findandmodify": name, "query": q, "remove": True},
            update(name, q, [{"$set": {"n": "$$p"}}], c={"p": 3}),
            {**modify(name, q, [{"$set": {"n": "$$p"}}]), "let": {"p": 1}},
        ]):
            yield f"option-{i}-{j}", body


def cases():
    for schema in [SCHEMAS[0], SCHEMAS[2], SCHEMAS[3], SCHEMAS[5]]:
        name = schema[0]
        setup = list(prepare(*schema))
        for label, command in requests(name):
            for level in ["queryPlanner", "executionStats"]:
                yield f"{name}-{label}-{level}", setup, {"explain": command, "verbosity": level}
                setup = []
        yield f"{name}-final", [], {"count": name}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_write_options_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
