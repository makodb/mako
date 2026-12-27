"""Measure proximity and text scans under read commands and non-mutating write plans."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_proximity_cases import normalize
from explain_text_or_cases import either
from explain_writes_cases import delete, modify, update
from geo_indexes_cases import create
from near_find_cases import CENTER, DISTANCE, MAX, NEAR, PICK, PLANE, SPHERE, SPHERICAL, documents, near
from text_aggregate_cases import DOCS
from text_indexes_cases import index
from text_query_cases import MATCH, RANK, query

DB = "explain_search_commands"
CHANGE = {"$set": {"touched": True}}


def requests(name, predicate, sort):
    count = {"count": name, "query": predicate}
    distinct = {"distinct": name, "key": "tag", "query": predicate}
    yield from [
        count, {**count, "limit": 3, "skip": 2}, {**count, "skip": 1},
        distinct, {**distinct, "key": "_id"},
        delete(name, predicate), delete(name, predicate, limit=1),
        update(name, predicate, CHANGE), update(name, predicate, CHANGE, multi=True),
        modify(name, predicate, CHANGE), modify(name, predicate, None),
        modify(name, predicate, CHANGE, fields=PICK), modify(name, predicate, CHANGE, new=True),
        update(name, predicate, CHANGE, sort=PICK), modify(name, predicate, None, sort=PICK),
        modify(name, predicate, CHANGE, sort=sort),
        {**count, "hint": "_id_"}, {**distinct, "hint": "_id_"},
        delete(name, predicate, hint="_id_"), modify(name, predicate, CHANGE, hint="_id_"),
    ]


def schemas():
    for name, sphere in [("flat", False), ("globe", True)]:
        anchor = CENTER if sphere else [0, 0]
        predicate = near(value=anchor)
        geo = [
            predicate, {**predicate, "tag": 1}, {**predicate, "tag": 5},
            near(NEAR, anchor, (MAX, 50000 if sphere else 2)), near(SPHERICAL, [0, 0]),
        ]
        yield name, documents(sphere), create(name, key={"loc": SPHERE if sphere else PLANE}), geo, {"d": DISTANCE}
    predicates = [
        MATCH, {**MATCH, "tag": 1}, query("blue sky"), query('"blue sky"'), query("the"), query("unmatched"),
        either({"_id": 9}), either({"_id": 1}), either({"_id": 1, "tag": 1}), either({"_id": 9}, tag=1),
    ]
    yield "books", DOCS, index("books"), predicates, RANK
    yield "empty", [], index("empty"), predicates[:3], RANK
    yield "plain", DOCS, None, [MATCH, near()], PICK
    yield "absent", [], None, [MATCH, near()], PICK


def cases():
    for name, rows, schema, queries, sort in schemas():
        setup = [{"insert": name, "documents": rows}] if rows else []
        if schema:
            setup.append(schema)
        for i, q in enumerate(queries):
            for j, body in enumerate(requests(name, q, sort)):
                for level in ["executionStats", "queryPlanner" if j % 2 else "allPlansExecution"]:
                    yield f"{name}-{i}-{j}-{level}", setup, {"explain": body, "verbosity": level}
                    setup = []
        yield f"{name}-count", [], {"count": name}
        for key in ["_id", "touched"]:
            yield f"{name}-unchanged-{key}", [], {"distinct": name, "key": key}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, cases(), normalize)
            db = conn[DB]
            assert set(db.list_collection_names()) == {s[0] for s in schemas() if s[0] != "absent"}
            for name, rows, *_ in schemas():
                assert list(db[name].find().sort("_id", 1)) == sorted(rows, key=lambda d: d["_id"])
            return records
        finally:
            conn.drop_database(DB)


def explain_search_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
