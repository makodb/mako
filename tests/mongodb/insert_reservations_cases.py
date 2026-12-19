"""RecordId allocation when an insert fails at validation or storage."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import WEAK, index
from validate_cases import normalize as normalize_validate

DB = "insert_reservations"


def scenarios():
    for ordered in (False, True):
        for i, ids in enumerate([
            [3], [4], [3, 2, 1], [1, 1], [1, 4, 2], [4, 2, 4], [1, 2, 3, 3],
            [0, 1, 2, 1, 3, 4, 3, 5], [0, 1, [], 1, 2], [1, 1, [], 3, 3, 4],
            [1, -1, 2, 3], [1, 1, 2, -1], [-1, 2, 2, 3],
        ]):
            for kind, create in [
                ("binary", {}), ("validated", {"validator": {"a": {"$gt": 0}}}),
                ("capped", {"capped": True, "size": 16384, "max": 5}),
                ("unique", {}), ("hashed", {}),
            ]:
                key = None
                if kind == "unique":
                    key = {"unique": True}
                elif kind == "hashed":
                    key = {"key": {"a": "hashed"}}
                docs = [{"_id": pos if key else value, "a": value} for pos, value in enumerate(ids, 11)]
                yield f"{kind}_{int(ordered)}_{i}", create, key, docs, ordered
        for i, ids in enumerate([["a", "A", "b"], ["è", "B", "E", "c", "d"], ["aa", "AA", "aA"]]):
            docs = [{"_id": value, "a": pos} for pos, value in enumerate(ids, 11)]
            yield f"locale_{int(ordered)}_{i}", {"collation": WEAK}, {}, docs, ordered
    for size in [499, 500, 501, 502]:
        docs = [{"_id": i + 10 if i != 500 else 4} for i in range(size)]
        yield f"boundary_{size}", {}, None, docs, False
    docs = [{"_id": 7, "a": [1, 2], "b": [3]}, {"_id": 8}]
    yield "parallel", {}, {"key": {"a": 1, "b": 1}}, docs, False


def commands():
    for label, create, key, docs, ordered in scenarios():
        changes = [{"create": label, **create}]
        if key is not None:
            changes.append(index(label, **key))
        changes.append({"insert": label, "documents": [{"_id": 4, "a": 4}]})
        yield f"write-{label}", changes, {"insert": label, "documents": docs, "ordered": ordered}
        yield f"append-{label}", [], {"insert": label, "documents": [{"_id": 999, "a": 999}]}
        yield f"check-{label}", [], {"validate": label}


def reads():
    for label, _, key, _, _ in scenarios():
        for i, hint in enumerate([{"$natural": 1}, "_id_"] + ([] if key is None else ["x"])):
            opts = {"filter": {"_id": 999}} if label.startswith("boundary") else {}
            yield f"ids-{label}-{i}", {"find": label, "hint": hint, "showRecordId": True, **opts}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        commands_checked = capture_commands(address, client, DB, commands(), normalize=normalize_validate)
        return commands_checked + capture_pipeline(address, client, DB, [], reads())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def insert_reservations_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
