"""Distinguish projection over fetched documents and index keys in MongoDB 8.0."""

from . import project_paths
from .collection_schedule import CollectionSchedule
from .terms import Contains, Kind, Long, Number, ok, require, same_pattern


SUITE = "projection-indexes"


def reply(table, row):
    return ok(cursor=Contains({"id": Long(0), "ns": "contract." + table, "firstBatch": [row]}))


def projected(row, spec, operation="find"):
    result, = project_paths.render([row], spec, set(), {}, operation)
    return result


def from_key(row, spec, path):
    """One scalar index key. A missing component and an explicit null share the key."""
    require(path in ("a", "a.b") and spec in ({path: 1}, {path: 1, "_id": 0}), "covered inclusion")
    item = row.get("a")
    require(type(item) is not list, "scalar index")
    if path == "a.b":
        item = item.get("b") if type(item) is dict else None
        require(type(item) is not list, "scalar index")
        item = {"b": item}
    return {**({"_id": row["_id"]} if "_id" not in spec else {}), "a": item}


def statistics(examined):
    stats = Contains({"nReturned": Number(1, True), "totalDocsExamined": Number(examined, True),
                      "totalKeysExamined": Kind.POSITIVE})
    return ok(executionStats=stats)


def find(s, row, spec, hint, path, *, scalar_keys=False, size=None):
    query = {"_id": row["_id"]}
    command = {"find": s.table, "filter": query, "projection": spec, "hint": hint}
    expected = reply(s.table, projected(row, spec))
    if hint == {"$natural": 1}:
        require(not scalar_keys and size is None, "natural scan requires data")
        pipeline = [{"$match": query}, {"$project": spec}]
        s.issue("document", {"aggregate": s.table, "pipeline": pipeline, "hint": hint, "cursor": {}},
                reply(s.table, projected(row, spec, "$project")))
        s.issue("document", command, expected)
        return

    prefix = next(iter(hint)) == "_id"
    require(size is not None and size > 1, "population for the full scan")
    # With a bound on the leading key, inspect just the matching row when a fetch is required.
    # Without one, distinguish the full fetch from the all-fields interpretation.
    narrowed = 0 if scalar_keys else 1
    s.issue("examine", {"explain": command, "verbosity": "executionStats"},
            statistics(narrowed if prefix else size), None if prefix else statistics(narrowed),
            comparison="any_order")
    if not scalar_keys:
        s.issue("document", command, expected)
        return

    index_result = reply(s.table, from_key(row, spec, path))
    different = not same_pattern(index_result, expected)
    if prefix:
        s.issue("key", command, index_result, expected if different else None)
    else:
        s.issue("document", command, expected, index_result if different else None,
                comparison="nonprefix")


def trial(path, reverse, driver):
    label = ("top" if path == "a" else "child") + ("_last" if reverse else "_first")
    s = CollectionSchedule("cover", "p", label, driver)
    samples = [{}, {"a": None}, {"a": "plain"}]
    if path == "a.b":
        samples.extend([{"a": {}}, {"a": {"b": None}}, {"a": {"c": 7}}, {"a": {"b": 9, "c": 7}}])
    rows = [{"_id": i, "tag": "stored", **sample} for i, sample in enumerate(samples, 1)]
    s.load(rows)
    key = {path: 1, "_id": 1} if reverse else {"_id": 1, path: 1}
    s.index(key)
    for row in rows:
        for spec in ({path: 1}, {path: 1, "_id": 0}):
            find(s, row, spec, {"$natural": 1}, path)
            find(s, row, spec, key, path, scalar_keys=True, size=len(rows))
        find(s, row, {path: 1, "tag": 1}, key, path, size=len(rows))

    # Adding just one array makes the index multikey. Re-read even the old scalar rows.
    arrays = [{"_id": 11, "a": [{"b": 1, "c": 1}, {"c": 2}]}, {"_id": 12, "a": []}]
    if path == "a.b":
        arrays.append({"_id": 13, "a": {"b": [3, 2, 3]}})
    s.load(arrays)
    for row in rows + arrays:
        for spec in ({path: 1}, {path: 1, "_id": 0}):
            find(s, row, spec, key, path, size=len(rows) + len(arrays))
    return s.finish()


def histories(*, driver):
    for path in ("a", "a.b"):
        for reverse in (False, True):
            yield trial(path, reverse, driver)
