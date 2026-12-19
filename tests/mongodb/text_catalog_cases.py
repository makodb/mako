"""Visibility and lifecycle of native text indexes under ordinary and strict API calls."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import KEY, STORED, index
from validate_cases import normalize as normalize_validate

DB = "native_text_catalog"
STRICT = {"apiVersion": "1", "apiStrict": True}
ROWS = [{"_id": 0, "title": "ocean blue", "tag": 1}, {"_id": 1, "title": 5, "tag": 2},
        {"_id": 2, "title": "blue", "tag": 3}, {"_id": 3, "title": "under the sea", "tag": 1}]


def sources():
    for i, opts in enumerate([
        {}, {"sparse": True}, {"hidden": True}, {"key": {"tag": 1, **KEY}},
        {"key": {**KEY, "tag": -1}}, {"partialFilterExpression": {"tag": 1}},
        {"textIndexVersion": 1}, {"textIndexVersion": 2}, {"language_override": "lang"},
    ]):
        yield f"items_{i}", opts


def metadata(name, api=None):
    return {"validateDBMetadata": 1, "apiParameters": api or {"version": "1", "strict": True},
            "db": DB, "collection": name}


def commands():
    yield "reset", [], {"dropDatabase": 1}
    for name, opts in sources():
        yield f"index-{name}", [{"insert": name, "documents": ROWS}], index(name, **opts)
        for i, api in enumerate([None, {"version": "1"}, {"version": "1", "deprecationErrors": True}]):
            yield f"metadata-{name}-{i}", [], metadata(name, api)
        for j, api in enumerate([{}, STRICT]):
            for i, pred in enumerate([{}, {"tag": 1}, {"_fts": "blue"}, {"_ftsx": 1.1}, {"title": "blue"}]):
                yield f"count-{name}-{j}-{i}", [], {"count": name, "hint": "search", "query": pred, **api}
            for field in ["_id", "tag", "title", "_fts", "_ftsx"]:
                yield f"distinct-{name}-{j}-{field}", [], {"distinct": name, "hint": "search", "key": field, **api}
    for i, target in enumerate(["search", STORED, KEY, "*", ["search"]]):
        name = f"changes_{i}"
        yield f"hidden-{i}", [index(name)], {"collMod": name, "index": {"name": "search", "hidden": True}}
        yield f"unhide-{i}", [], {"collMod": name, "index": {"keyPattern": STORED, "hidden": False}}
        yield f"check-{i}", [], metadata(name)
        yield f"drop-{i}", [], {"dropIndexes": name, "index": target}
        yield f"after-{i}", [], metadata(name)
        yield f"new-{i}", [], index(name, {"body": "text"}, "new")
        yield f"verify-{i}", [], {"validate": name}


def queries():
    for name, _ in sources():
        for j, api in enumerate([{}, STRICT]):
            yield f"list-{name}-{j}", {"listIndexes": name, **api}, []
            for i, pred in enumerate([{}, {"tag": 1}, {"_fts": "blue"}, {"_ftsx": 1.1}, {"title": "blue"}]):
                yield f"find-{name}-{j}-{i}", {
                    "find": name, "filter": pred, "hint": "search", "sort": {"_id": 1}, **api,
                }, []


def capture(address, client):
    records = capture_commands(address, client, DB, commands(), normalize=normalize_validate)
    records += capture_pipeline(address, client, DB, [], queries())
    # Later validateDBMetadata tests can inspect every database.
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_catalog_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
