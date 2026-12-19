"""The path collector used by a distinct on a view can also run in a pipeline."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "distinct_path_expression"
VALUES = [
    [1, 1, 2], [], [None, None], {"a": [1, 1, 2]}, [{"a": [3, 5]}, {"a": 3, "b": 4}],
    [["c", "d"], ["c", "d"], "x"], "xyz", None, [3, 2, 1], ["A", "B", "a", "b", "A"],
    {"0": {"a": ["É", "e", "E"]}}, [{"a": ["b", "A", "B", "a"]}, {"a": "E"}],
    [{"a": [{"y": 1}, {"y": 3}]}, {"a": {"y": 1}}], [{"0": "B"}, {"0": "A"}],
    [[{"a": 42}]], [1, 1.0, 0, None, False, True], [{"a": None}, {"b": 4}],
]


def cases():
    inputs = ["f", "f.a", "f.a.0", "f.a.y", "f.0", "f.1", "f.0.a", "f.0.0.a", "f.00", "f.-1",
              "f.0001.a", "f.0.a.1", "f.9999999999999999999999", "_id", "g", ["f"], {"$const": "f"},
              {"$literal": "f.a"}, "$f", "$$NOW", [], ["f", "k"], ["$$q", "f"], 42, [1], None, "",
              "f..g", "f.$x", "f.", {"$concat": ["f", ".a"]}, {"$literal": "$key"}, {"x": 1}]
    for i, arg in enumerate(inputs):
        expression = {"$_internalFindAllValuesAtPath": arg}
        for j, body in enumerate([{"$project": {"v": expression, "_id": 0}},
                                  {"$set": {"v": expression}},
                                  {"$replaceWith": {"x": {"$size": expression}}}]):
            for k, opts in enumerate([{}, {"apiVersion": "1", "apiStrict": True},
                                      {"collation": {"locale": "en", "strength": 1}}]):
                yield f"arg-{i}-{j}-{k}", aggregate([body], (0, 2, 101)[k], **opts), []


def capture(address, client):
    documents = [{"_id": i, "f": x} for i, x in enumerate(VALUES)] + [{"_id": 99}]
    setup = [{"insert": "left", "documents": documents}]
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_pipeline(address, client, DB, setup, cases())
        finally:
            conn.drop_database(DB)


def distinct_path_expression_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
