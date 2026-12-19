"""View defaults, cross-view dependencies and the system.views catalog."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK

DB = "collation_views"
DEFAULTS = [None, SIMPLE, WEAK, {"locale": "sv", "strength": 1}, {"locale": "fr_CA"},
            {"locale": "en", "numericOrdering": True}, {"locale": "tr", "strength": 2}]
MATCH = [{"$match": {"a": "A"}}]


def locale(spec):
    return {} if spec is None else {"collation": spec}


def view(name, source, spec=None, stages=None):
    return {"create": name, "viewOn": source, "pipeline": stages or [], **locale(spec)}


def joins(name):
    lookup = {"$lookup": {"from": name, "localField": "a", "foreignField": "a", "as": "m"}}
    return [
        lookup, {"$unionWith": name}, {"$graphLookup": {"from": name, "startWith": "$a",
            "connectFromField": "a", "connectToField": "a", "as": "m"}},
        {"$facet": {"f": [lookup]}}, {"$unionWith": {"coll": "c", "pipeline": [lookup]}},
    ]


def commands():
    yield "base", [], {"create": "c", "collation": WEAK}
    for i, spec in enumerate(DEFAULTS):
        name = f"v{i}"
        yield f"create-{name}", [], view(name, "c", spec, MATCH)
        for j, other in enumerate(DEFAULTS):
            yield f"repeat-{i}-{j}", [], view(name, "c", other, MATCH)
            yield f"nested-{i}-{j}", [], view(f"nested_{i}_{j}", name, other)
        yield f"source-{i}", [], view(name, "other", DEFAULTS[i - 1])
        yield f"pipeline-{i}", [], view(name, "c", DEFAULTS[i - 1])
    for i, spec in enumerate(DEFAULTS):
        for j, base in enumerate(["v0", "v2"]):
            name = f"modify_{i}_{j}"
            yield f"modify-{i}-{j}", [view(name, "c", spec)], {"collMod": name, "viewOn": base, "pipeline": MATCH}
            for k, stage in enumerate(joins(base)):
                label = f"join_{i}_{j}_{k}"
                yield label, [], view(label, "c", spec, [stage])
                parent = "parent_" + label
                yield f"reverse-{label}", [view("child_" + label, "c", spec, [joins(parent)[k]])], view(parent, "c", DEFAULTS[j * 2])


def listings():
    for i in range(len(DEFAULTS)):
        for name in [f"v{i}", f"modify_{i}_0", f"modify_{i}_1"]:
            yield f"info-{name}", {"listCollections": 1, "filter": {"name": name}}, []
    yield "definitions", {"find": "system.views", "sort": {"_id": 1}, "batchSize": 11}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        checked = capture_commands(address, client, DB, commands())
        return checked + capture_pipeline(address, client, DB, [], listings())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_views_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
