"""Position clustered tailable cursors with majority reads over converted capped collections."""
from aggregation_replay import capture_cursor_steps, compare_pipeline
from clustered_collections_cases import CLUSTER
from tailable_cases import NAME, find

DB = "clustered_tail"
MAJORITY = {"readConcern": {"level": "majority"}}


def insert(*values):
    return {"insert": NAME, "documents": [{"_id": n, "active": n in (1, 3, 9, "last")} for n in values]}


def remove(n):
    return {"delete": NAME, "deletes": [{"q": {"_id": n}, "limit": 1}]}


def reset(*values):
    setup = [{"drop": NAME}, {"create": NAME, "clusteredIndex": CLUSTER}]
    if values:
        setup.append(insert(*values))
    return [*setup, {"convertToCapped": NAME, "size": 16384}]


def cases():
    for populated in (False, True):
        setup = reset(5, 3, 7, 1) if populated else reset()
        for i, level in enumerate([None, "local", "available", "majority", "snapshot", "linearizable"]):
            opts = {"readConcern": {"level": level}} if level else {}
            for size in (0, 1, 8):
                yield f"concern-{populated}-{i}-{size}", setup, find(batchSize=size, **opts), [
                    ([insert(10)], {}), ([], {"batchSize": 2}),
                ]
    for i, opt in enumerate([
        {}, {"skip": 1}, {"limit": 1}, {"returnKey": True}, {"showRecordId": True},
        {"projection": {"pos": {"$meta": "recordId"}}}, {"hint": {"$natural": -1}},
        {"filter": {"active": True}}, {"filter": {"_id": {"$gt": 6}}}, {"filter": {"_id": 1}},
    ]):
        for size in (1, 2, 10):
            for j, edits in enumerate([
                [insert(0, 2, 8)], [remove(1)], [remove(3)], [remove("last")],
                [remove(1), insert(1)], [{"collMod": NAME, "cappedMax": 2}],
            ]):
                command = find(batchSize=size, **MAJORITY, **opt)
                yield f"position-{i}-{size}-{j}", reset(3, 1, 5, "last"), command, [
                    (edits, {}), ([insert(9, "tail")], {"batchSize": 2}), ([], {}),
                ]


def capture(address, client):
    with client(address) as connection:
        connection.drop_database(DB)
        try:
            return capture_cursor_steps(address, client, DB, cases())
        finally:
            connection.drop_database(DB)


def clustered_tailable_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
