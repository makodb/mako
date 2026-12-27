"""A view's comparison rules are independent of its physical source index."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK, index
from collation_views_cases import DEFAULTS, locale, view

DB = "collation_view_reads"
BASES = [None, WEAK, DEFAULTS[3]]
VALUES = [("B", "I"), ("x", "i"), ("A", "a"), ("è", "A"), ("m", "á"), ("z10", "à"), ("z2", "a")]
DOCS = [{"_id": k, "n": i, "a": v} for i, (k, v) in enumerate(VALUES)]


def setup():
    for i, base in enumerate(BASES):
        coll = f"c{i}"
        yield {"create": coll, **locale(base)}
        yield {"insert": coll, "documents": DOCS}
        yield index(coll)
        for j, spec in enumerate(DEFAULTS):
            name = f"v{i}_{j}"
            yield view(name, coll, spec)
            yield view("selected_" + name, name, spec, [{"$match": {"a": "A"}}])


def requests():
    for i, _ in enumerate(BASES):
        for j, spec in enumerate(DEFAULTS):
            for prefix in ["", "selected_"]:
                name = f"{prefix}v{i}_{j}"
                for k, requested in enumerate([None, {}, spec, SIMPLE, WEAK, DEFAULTS[3]]):
                    yield f"{name}-{k}", name, locale(requested)


def reads():
    for tag, name, options in requests():
        for i, (query, ordering, hint) in enumerate([
            ({}, {"_id": 1}, None), ({"_id": "a"}, None, None),
            ({"_id": "e"}, None, "_id_"), ({"_id": {"$gte": "e"}}, {"_id": -1}, None),
            ({"a": "a"}, {"n": 1}, "x"), ({"a": "I"}, {"_id": 1}, None),
        ]):
            opts = {**options}
            if ordering:
                opts["sort"] = ordering
            if hint:
                opts["hint"] = hint
            yield f"find-{tag}-{i}", {"find": name, "filter": query, "batchSize": 2, **opts}, []
        for i, pipe in enumerate([
            [{"$match": {"_id": {"$in": ["a", "E", "Z02"]}}}, {"$sort": {"_id": 1}}],
            [{"$group": {"_id": "$a", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
            [{"$sort": {"_id": 1}}, {"$project": {"e": {"$eq": ["$a", "a"]}}}],
        ]):
            yield f"aggregate-{tag}-{i}", aggregate(pipe, 2, name, **options), []


def commands():
    for tag, name, options in requests():
        for i, query in enumerate([{"_id": "a"}, {"_id": {"$lt": "F"}}, {"a": "a"}, {"a": "i"}]):
            yield f"count-{tag}-{i}", [], {"count": name, "query": query, **options}
        for i, key in enumerate(["a", "_id"]):
            yield f"distinct-{tag}-{i}", [], {"distinct": name, "key": key, "query": {key: "a"}, **options}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        checked = capture_pipeline(address, client, DB, list(setup()), reads())
        return checked + capture_commands(address, client, DB, commands())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_view_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
