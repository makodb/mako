"""Count and distinct expand views, then explain the resulting aggregation."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_groups_cases import normalize as aggregate
from explain_views_cases import VIEWS, SIMPLE, WEAK, NAMED, INDEX, prepare

DB = "explain_view_reads"


def normalize(db, command, reply):
    if "explainVersion" not in reply:
        return
    expanded = reply["command"]
    assert "$db" not in expanded and expanded["aggregate"] in {"source", "clustered", "missing"}
    assert list(expanded)[:3] == ["aggregate", "pipeline", "cursor"]
    body = {"explain": expanded, "verbosity": command["verbosity"]}
    reply["command"] = {**expanded, "$db": db.name}
    aggregate(db, body, reply)
    reply["command"] = expanded


def plans(name):
    queries = [{}, {"k": 1}, {"k": 99}, {"_id": 2}, {"_id": {"$gt": 2}}, {"k": {"$gte": 1}},
               {"n": {"$lt": 4}}, {"k": {"$in": [0, 2]}}, {"_id": "a"}, {"n": 88}]
    for i, query in enumerate(queries):
        for j, extra in enumerate([{}, {"skip": 0}, {"limit": 3}, {"skip": 1, "limit": -2}, {"skip": 23}]):
            yield f"count-{i}-{j}", {"count": name, "query": query, **extra}
        for j, key in enumerate(["k", "_id", "n", "x", "x.0", "x.y"]):
            yield f"distinct-{i}-{j}", {"distinct": name, "key": key, "query": query}
    options = [{"hint": h} for h in ["category", {"k": 1}, "_id_", {"$natural": -1}, "unknown"]]
    options += [{"collation": v} for v in [SIMPLE, WEAK, {}]]
    options += [{"comment": "query"}, {"readConcern": {"level": "local"}}, {"readConcern": {}},
                {"maxTimeMS": 0}, {"maxTimeMS": 20000}, {"query": None}, {"query": 42},
                {"let": {"k": 1}}, {"apiVersion": "1", "apiStrict": True}]
    for i, base in enumerate([{"count": name}, {"distinct": name, "key": "k"}]):
        for j, extra in enumerate(options):
            yield f"option-{i}-{j}", {**base, **extra}
    for i, opts in enumerate([{"skip": 1.9}, {"skip": -1}, {"limit": -2.1}, {"limit": 0}, {"limit": False}]):
        yield f"limits-{i}", {"count": name, **opts}
    for i, key in enumerate(["", "a..b", "k.$x", "$n", 3]):
        yield f"key-{i}", {"distinct": name, "key": key}


def cases(name):
    # Keep the reset in the recorded setup. Native tests replay the
    # entire trace on a single store, including independent groups.
    setup = [{"dropDatabase": 1}, *prepare("source", {}, True, [INDEX]),
             *prepare("clustered", {"clusteredIndex": NAMED}, True, [INDEX])]
    for view, parent, pipe, locale in VIEWS:
        setup.append({"create": view, "viewOn": parent, "pipeline": pipe,
                      **({"collation": locale} if locale else {})})
        if view == name:
            break
    for i, (label, body) in enumerate(plans(name)):
        for level in ["executionStats", "allPlansExecution" if i % 2 else "queryPlanner"]:
            yield f"{name}-{label}-{level}", setup, {"explain": body, "verbosity": level}
            setup = []


def capture(address, client):
    # The source and dependency chain are recreated for each independent
    # group. Each group's input is also a standalone replay.
    with client(address) as conn:
        records = []
        try:
            for name, *_ in VIEWS:
                records.extend(capture_commands(address, client, DB, cases(name), normalize, independent_setups=True))
            return records
        finally:
            conn.drop_database(DB)


def explain_view_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
