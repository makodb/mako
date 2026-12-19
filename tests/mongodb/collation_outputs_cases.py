"""Check source, destination and unique-index collations in terminal writes."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline, normalize_collection_uuids
from collation_indexes_cases import SIMPLE, WEAK, index
from collation_views_cases import locale, view

DB = "collation_outputs"
COMPARE = [{"$set": {"same": {"$eq": ["A", "a"]}, "equal": {"$eq": ["$k", "$$new.k"]}}}]


def destination(name, spec, ident="A", **options):
    if spec is None:
        return []
    return [{"create": name, **locale(spec), **options},
            {"insert": name, "documents": [{"_id": ident, "k": "A", "value": 10}]}]


def matched(source, operation, default):
    for i, mode in enumerate(["merge", "replace", "keepExisting", "fail", COMPARE]):
        for j, on in enumerate([None, "_id", ["_id"]]):
            target = f"id_{source}_{i}_{j}"
            spec = {"into": target, "whenMatched": mode}
            if on:
                spec["on"] = on
            pipeline = [{"$merge": spec}]
            yield target, destination(target, default), aggregate(pipeline, i % 2, source, **locale(operation)), [
                {"find": target, "sort": {"_id": 1}, "batchSize": 1}]


def by_key(source, operation, default):
    for i, (idx, options) in enumerate([
        (SIMPLE, {}), (WEAK, {}), (SIMPLE, {"hidden": True}), (WEAK, {"hidden": True}),
        (WEAK, {"partialFilterExpression": {"k": {"$exists": True}}}),
        (WEAK, {"sparse": True}), (SIMPLE, {"sparse": True}), (None, {}),
    ]):
        for j, mode in enumerate(["merge", "replace", COMPARE]):
            name = f"key_{source}_{i}_{j}"
            setup = destination(name, default)
            setup.append(index(name, {"k": 1}, name="k", unique=True, **locale(idx), **options))
            pipeline = [{"$unset": "_id"}, {"$merge": {"into": name, "on": "k", "whenMatched": mode}}]
            yield name, setup, aggregate(pipeline, j % 2, source, **locale(operation)), [
                {"find": name, "sort": {"score": 1, "k": 1}, "projection": {"_id": 0}, "batchSize": 1}]


def replacements(source, operation, default):
    for i, options in enumerate([{}, {"idIndex": {"v": 1, "key": {"_id": 1}, "name": "_id_"}}]):
        if i and default != SIMPLE:
            continue
        name = f"out_{source}_{i}"
        setup = destination(name, default, **options)
        if default:
            setup.append(index(name, {"k": 1}, name="k", unique=True))
            setup.append(index(name, {"score": -1}, name="score", collation=WEAK))
        yield name, setup, aggregate([{"$out": name}], i, source, **locale(operation)), [
            {"find": name, "filter": {"k": "A"}}, {"listIndexes": name},
            {"listCollections": 1, "filter": {"name": name}},
        ]


def scenarios():
    for i, (base, operation) in enumerate([
        (None, None), (None, WEAK), (WEAK, None), (WEAK, SIMPLE),
    ]):
        for j, default in enumerate([None, SIMPLE, WEAK]):
            source = f"c{i}_{j}"
            setup = [{"create": source, **locale(base)},
                     {"insert": source, "documents": [{"_id": "a", "k": "a", "score": 5}]}]
            cases = []
            groups = [matched, replacements]
            if default:
                groups.append(by_key)
            for group in groups:
                for name, changes, request, checks in group(source, operation, default):
                    setup.extend(changes)
                    cases.append((name, request, []))
                    cases.extend((f"{name}-read-{k}", check, []) for k, check in enumerate(checks))
            yield setup, cases

def view_targets():
    setup = [{"create": "src", **locale(WEAK)}, {"insert": "src", "documents": [{"_id": 1, "k": "a"}]}]
    cases = []
    for i, default in enumerate([SIMPLE, WEAK]):
        name = f"v{i}"
        setup.append(view(name, "src", default))
        cases.append((name, {"listCollections": 1, "filter": {"name": name}}, []))
        for j, spec in enumerate([None, SIMPLE, WEAK]):
            for k, target in enumerate([
                {"$merge": name}, {"$merge": {"into": name, "on": "_id"}},
                {"$merge": {"into": name, "on": "k"}}, {"$out": name},
            ]):
                for empty in [False, True]:
                    pipeline = ([{"$match": {"_id": 0}}] if empty else []) + [target]
                    for batch in [0, 1]:
                        tag = f"view-{i}-{j}-{k}-{empty}-{batch}"
                        cases.append((tag, aggregate(pipeline, batch, "src", **locale(spec)), []))
    return setup, cases


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = []
            for setup, cases in scenarios():
                rows.extend(capture_pipeline(address, client, DB, setup, cases))
            rows.extend(capture_pipeline(address, client, DB, *view_targets()))
            return normalize_collection_uuids(rows)
        finally:
            conn.drop_database(DB)


def collation_outputs_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
