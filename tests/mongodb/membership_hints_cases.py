"""Hint failures render canonicalized membership predicates in input order."""
from bson import Int64, Regex

from aggregation_replay import aggregate, capture_commands, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK, index
from collation_views_cases import locale, view

DB = "membership_hints"


def commands():
    values = [[2, 0], [2, 0, 2, 1], [2, 2], [2, Int64(2), 2.0], ["B", "b", "A"],
              ["b", "A", "a", "b"], ["a", "A"], ["A", "a", "á"], [1, None, 0, None],
              [3, Regex("ab"), 1, Regex("a")], [{"a": 1}, {"b": 1}, {"a": 1}]]
    for i, (spec, index_spec, options) in enumerate([
        (None, None, {}), (WEAK, None, {}), (None, WEAK, {}), (WEAK, SIMPLE, {}),
        (None, WEAK, {"key": {"x": 1, "a": 1}, "hidden": True}),
        (WEAK, SIMPLE, {"key": {"$**": 1}}), (WEAK, SIMPLE, {"key": {"x": 1}}),
    ]):
        name = f"c{i}"
        nested = f"v{i}"
        setup = [{"create": name, **locale(spec)}, {"insert": name, "documents": [{"_id": 1, "a": 1}]},
                 index(name, **locale(index_spec), **options), view(nested, name, spec)]
        for source in [name, nested]:
            for j, terms in enumerate(values):
                for k, query in enumerate([{"a": {"$in": terms}}, {"$or": [{"a": x} for x in terms]}]):
                    for op, command in enumerate([
                        {"count": source, "query": query}, {"distinct": source, "key": "a", "query": query},
                        {"find": source, "filter": query}, aggregate([{"$match": query}], 1, source),
                    ]):
                        for opt, ordering in enumerate([None] if source == nested else [None, WEAK if not spec else SIMPLE]):
                            yield f"hint-{source}-{j}-{k}-{op}-{opt}", setup, {
                                **command, "hint": "absent", **locale(ordering),
                            }
                            setup = []
                    if source != nested and j in {1, 4, 6, 8, 10}:
                        for opt, ordering in enumerate([None, WEAK if not spec else SIMPLE]):
                            options = {"hint": "absent", **locale(ordering)}
                            for op, change in enumerate([
                                {"findAndModify": name, "query": query, "remove": True, **options},
                                {"delete": name, "deletes": [{"q": query, "limit": 1, **options}]},
                                {"update": name, "updates": [{"q": query, "u": {"$set": {"x": 1}}, **options}]},
                            ]):
                                yield f"write-{name}-{j}-{k}-{op}-{opt}", [], change

    # A wildcard hint first materializes bounds for the projected paths.
    # Even a failed scan can therefore affect how the query is printed.
    setup = [{"create": "wild", **locale(WEAK)},
             {"insert": "wild", "documents": [{"_id": 1, "a": 1}]},
             index("wild", {"$**": 1}, wildcardProjection={"x": 0})]
    for path in ["a", "x", "_id", "nested.a"]:
        for i, terms in enumerate([[2, 1, 2], ["I", "á", "I"], [1, None, 0, None],
                                   [{"z": 3}, {"z": 2}, {"z": 3}], [[3], [1], [3]]]):
            for op in (["$nin", "$in"] if i >= 2 else ["$nin"]):
                query = {path: {op: terms}}
                for j, spec in enumerate([None, SIMPLE]):
                    for k, request in enumerate([
                        {"count": "wild", "query": query}, {"distinct": "wild", "key": "a", "query": query},
                        {"find": "wild", "filter": query}, aggregate([{"$match": query}], 1, "wild"),
                        {"findAndModify": "wild", "query": query, "remove": True},
                    ]):
                        yield f"wild-{path}-{i}-{op}-{j}-{k}", setup, {**request, "hint": "x", **locale(spec)}
                        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        rows = capture_commands(address, client, DB, commands())
        assert all(not item["expected"]["ok"] or item["expected"].get("writeErrors") for item in rows)
        return rows
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def membership_hints_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
