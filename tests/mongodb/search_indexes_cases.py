"""Search index command envelopes when no Atlas Search service is configured."""
from bson import BSON, Binary, Int64
from pymongo.errors import OperationFailure
from pymongo.operations import SearchIndexModel

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from query_controls_cases import envelope
from transaction_generic_wire_cases import frame

DB = "search_admin_probe"
CREATE = "createSearchIndexes"
UPDATE = "updateSearchIndex"
DROP = "dropSearchIndex"
LIST = "listSearchIndexes"
DEF = {"mappings": {"dynamic": True}}
INDEX = {"name": "by_body", "definition": DEF}
TYPES = [None, True, False, 1, 1.5, Int64(1), {}, [], [1], "x", "", Binary(b"x"), Binary(bytes(16), 4)]


def cases():
    setup = [{"dropDatabase": 1}, {"create": "c"}, {"create": "v", "viewOn": "c", "pipeline": []}]
    for request in [{CREATE: "c", "indexes": [INDEX]}, {UPDATE: "c", **INDEX},
                    {DROP: "c", "name": "by_body"}, {LIST: "c"}]:
        name = next(iter(request))
        for i, extra in enumerate(envelope()):
            yield f"{name}-envelope-{i}", setup, {**request, **extra}
            setup = []
        for i, value in enumerate([*TYPES, ".bad", "a\x00b", "a$b", "v", "missing", "c", "x" * 260]):
            for j, more in enumerate([{}, request, {**request, "help": True}, {**request, "unknown": 1}]):
                yield f"{name}-target-{i}-{j}", [], {**{name: value}, **{k: v for k, v in more.items() if k != name}}
        for key in ["id", "name", "definition", "indexes", "type", "collectionUUID"]:
            for i, value in enumerate(TYPES):
                yield f"{name}-{key}-{i}", [], {**request, key: value}
    for i, more in enumerate([{"id": "x", "name": "by_body"}, {"cursor": {}}, {"cursor": {"batchSize": 1}},
                              {"pipeline": []}, {"viewName": "v"}, {"name": "by_body", "help": True}]):
        yield f"list-extra-{i}", [], {LIST: "c", **more}
    for i, model in enumerate([
        *TYPES, INDEX, {"definition": DEF}, {"name": "foo"}, {"type": "search"}, {"type": "vectorSearch"},
        {"definition": {}, "type": "bad"}, {**INDEX, "unknown": 1},
        *[{**INDEX, key: value} for key in ["name", "type", "definition", "id"] for value in TYPES],
        {"name": "vector", "type": "vectorSearch", "definition": {"fields": [
            {"type": "vector", "path": "v", "numDimensions": 3, "similarity": "cosine"}]}},
    ]):
        yield f"model-{i}", [], {CREATE: "c", "indexes": [model]}
    for i, models in enumerate([[], [INDEX, INDEX], [INDEX, 1], [INDEX, {}], [{"name": "n"}, 1], [{}, {"unknown": 1}]]):
        yield f"models-{i}", [], {CREATE: "c", "indexes": models}


def wire():
    for name in [LIST, CREATE, UPDATE, DROP]:
        for i, extra in enumerate([{}, {"help": True}, {"maxTimeMS": -1}, {"indexes": [INDEX]},
                                   {"name": "a"}, {"definition": {}}, {"unknown": 1}]):
            request = BSON.encode({name: "c", **extra, "$db": DB})
            for identifier in ["name", "indexes", "definition", "extra"]:
                yield f"wire-{name}-{i}-{identifier}", frame(request, i % 2, sequence=(identifier, [INDEX]))


def capture(address, client):
    return capture_commands(address, client, DB, cases()) + capture_wire(address, wire())


def search_indexes_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as connection:
            c = connection[DB].c
            c.insert_one({"_id": 1, "body": "retained"})
            before = list(c.list_indexes())
            for operation in [
                lambda: c.create_search_index(SearchIndexModel(**INDEX)),
                lambda: c.update_search_index("by_body", DEF),
                lambda: c.drop_search_index("by_body"),
                lambda: list(c.list_search_indexes("by_body")),
            ]:
                try:
                    operation()
                    raise AssertionError("search service unexpectedly available")
                except OperationFailure as error:
                    assert error.code == 31082, error.details
                assert list(c.list_indexes()) == before
                assert list(c.find({})) == [{"_id": 1, "body": "retained"}]
    return checks + 12
