"""Collection default resolution, locale syntax and index inheritance."""
from bson import Binary

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import LOCALES, SIMPLE, WEAK, index
from collation_options_cases import cases as read_options

DB = "collation_collections"


def options():
    for tag, command, _ in read_options():
        if tag.startswith("find-c-"):
            yield command["collation"]


def commands():
    for i, spec in enumerate(options()):
        yield f"syntax-{i}", [], {"create": f"syntax_{i}", "collation": spec}
    for i, spec in enumerate(LOCALES):
        name = f"locale_{i}"
        for j in range(2):
            yield f"create-{i}-{j}", [], {"create": name, "collation": spec}
        for j, opts in enumerate([{}, {"collation": SIMPLE}, {"collation": WEAK}]):
            yield f"inherit-{i}-{j}", [], index(name, name=f"key_{j}", **opts)
            yield f"id-{i}-{j}", [], index(name, key={"_id": 1}, name="_id_", **opts)
        for j, key in enumerate([{"h": "hashed"}, {"g": "2d"}, {"s": "2dsphere"}, {"x": "text"}]):
            yield f"kind-{i}-{j}", [], index(name, key=key, name=f"kind_{j}")
        yield f"old-{i}", [], index(name, key={"v": 1}, name="version_one", v=1)
    for i, other in enumerate([
        {"validator": {"a": "A"}}, {"capped": True, "size": 3000, "max": 10},
        {"capped": True, "size": 1024, "validator": {"a": "A"}, "validationLevel": "moderate"},
        {"validationAction": "warn"}, {"apiVersion": "1", "apiStrict": True},
    ]):
        yield f"extra-{i}", [], {"create": f"extra_{i}", "collation": WEAK, **other}


def listings():
    for i, _ in enumerate(options()):
        yield f"syntax-list-{i}", {"listIndexes": f"syntax_{i}"}, []
    for name in [f"locale_{i}" for i in range(len(LOCALES))] + [f"extra_{i}" for i in range(5)]:
        for batch in [1, 101]:
            yield f"list-{name}-{batch}", {"listIndexes": name, "cursor": {"batchSize": batch}}, []
        yield f"info-{name}", {"listCollections": 1, "filter": {"name": name}}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_commands(address, client, DB, commands())
        results = capture_pipeline(address, client, DB, [], listings())
        for row in results:
            if "listCollections" in row["command"]:
                row["normalizeCollectionUUID"] = True
                for entry in row["expected"]["rows"]:
                    uuid = entry["info"]["uuid"]
                    assert isinstance(uuid, Binary) and uuid.subtype == 4 and len(uuid) == 16
                    entry["info"]["uuid"] = Binary(bytes(16), 4)
        return records + results
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_collections_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
