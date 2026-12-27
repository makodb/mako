"""Check the document actually selected by sorted writes, including tied keys."""
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import NAMED
from explain_count_cases import prepare, SCHEMAS
from explain_writes_cases import modify, update
from explain_write_sorts_cases import FILTERS, SORTS

DB = "write_selection"
ORDINAL = {"key": {"n": 1}, "name": "ordinal"}
CATEGORY = {"key": {"k": 1}, "name": "category"}


def cases():
    for schema in [
        *SCHEMAS[2:],
        ("two", {}, True, [CATEGORY, ORDINAL]),
        ("two_keys", {"clusteredIndex": NAMED}, True, [CATEGORY, ORDINAL]),
        ("descending", {}, True, [{"key": {"k": -1}, "name": "category"}]),
    ]:
        name = schema[0]
        setup = list(prepare(*schema))
        for i, q in enumerate(FILTERS):
            for j, sort in enumerate(SORTS):
                key = f"{name}-{i}-{j}"
                # Both writes use the same query and order. Only a separate,
                # unindexed field changes, so the same document should win.
                yield f"{key}-write", setup, update(name, q, {"$set": {"mark": key}}, sort=sort)
                setup = []
                yield f"{key}-chosen", [], {"distinct": name, "key": "n", "query": {"mark": key}}
                yield f"{key}-modify", [], modify(name, q, {"$unset": {"mark": 1}}, sort=sort)
        for i, hint in enumerate(["category", "_id_", {"$natural": 1}, {"$natural": -1}]):
            for j, sort in enumerate([{"k": 1}, {"k": -1}, {"n": -1}]):
                yield f"{name}-hint-{i}-{j}", [], modify(
                    name, {"n": {"$gte": 3}}, {"$inc": {"seen": 1}}, sort=sort, hint=hint, new=True)
        for i, sort in enumerate([{"k": -1}, {"k": 1}, {"n": 1}, {"_id": -1}, {"k": -1}]):
            yield f"{name}-remove-{i}", [], modify(name, {}, None, sort=sort)
        yield f"{name}-remaining", [], {"distinct": name, "key": "n"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases())
        finally:
            conn.drop_database(DB)


def write_selection_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
