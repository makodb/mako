"""Read metadata through pushed projections, ordered sources and residual stages."""

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from find_metadata_cases import INDEX, SORT
from record_ids_cases import RID, STRICT
from return_keys_cases import KEYS, setup

DB = "aggregate_metadata"
KEYS_ONLY = {"r": RID, "k": INDEX}
ALL = {**KEYS_ONLY, "s": SORT}
TYPES = {k: {"$type": v} for k, v in ALL.items()}


def cases():
    for name in ("plain", "simple", "compound"):
        for i, hint in enumerate([{}, {"hint": "_id_"}, {"hint": {"$natural": -1}},
                                  *([{"hint": "w"}] if name != "plain" else [])]):
            for j, query in enumerate([{}, {"_id": 1}, {"_id": {"$gt": 13}}, {"a": 3},
                                       {"a": {"$in": [1, 3]}}]):
                for k, prefix in enumerate([
                    [], [{"$sort": {"_id": 1}}], [{"$sort": {"n": -1}}, {"$limit": 4}],
                    [{"$sort": {"a": 1}}], [{"$skip": 1}], [{"$limit": 2}],
                    [{"$set": {"b": 12}}], [{"$project": {"n": 1}}],
                ]):
                    for p, spec in enumerate([KEYS_ONLY, {"_id": 0, **ALL}, {"b": 1, **TYPES}]):
                        pipe = [{"$match": query}, *prefix, {"$project": spec}]
                        yield f"project-{name}-{i}-{j}-{k}-{p}", aggregate(pipe, 3, name, **hint), []

    for name, key in KEYS.items():
        field = next(iter(key)) if name != "wild" else "a"
        for i, condition in enumerate([1, 3, {"$gte": 1}, {"$in": [1, 3]}, {"$exists": True}]):
            for j, order in enumerate([{"_id": -1}, {field: 1}, {"n": 1, "b": -1}]):
                for k, stage in enumerate([
                    {"$project": {"n": 1, **ALL}}, {"$set": {"m": ALL}},
                    {"$group": {"_id": None, "keys": {"$push": ALL}}},
                ]):
                    pipe = [{"$match": {field: condition}}, {"$sort": order}, stage]
                    yield f"index-{name}-{i}-{j}-{k}", aggregate(pipe, 2, name, hint="w"), []

    for name in ("simple", "missing"):
        for i, opts in enumerate([{}, STRICT, {"hint": "_id_"}, {"hint": "missing"}]):
            for j, prefix in enumerate([[], [{"$sort": {"a": 1}}], [{"$limit": 1}]]):
                for k, spec in enumerate([
                    {"_id": 0, "r": RID}, {"_id": 0, "k": INDEX}, {"_id": 0, "s": SORT},
                    {"k": INDEX, "r": RID, "m": {"$type": RID}}, {"b": 0, **KEYS_ONLY},
                    {"s": SORT, "n": 0}, {"m.s": SORT}, {"v": {"$literal": SORT}},
                ]):
                    yield f"option-{name}-{i}-{j}-{k}", aggregate(
                        [*prefix, {"$project": spec}], 0, name, **opts), []

    for i, prefix in enumerate([[], [{"$sort": {"n": -1}}], [{"$sort": {"a": 1}}]]):
        for j, stages in enumerate([
            [{"$replaceWith": "$$ROOT"}], [{"$set": {"m": RID}}], [{"$unwind": "$a"}],
            [{"$unset": "a"}], [{"$group": {"_id": None}}], [{"$project": {"record": RID}}],
            [{"$project": {"record": RID, "key": INDEX}}], [{"$sort": {"b": 1}}],
            [{"$limit": 5}, {"$sort": {"b": -1, "_id": -1}}],
        ]):
            for k, opts in enumerate([{}, {"hint": "w"}]):
                pipe = [*prefix, *stages, {"$project": {"n": 1, "record": 1, "key": 1, **ALL}}]
                yield f"residual-{i}-{j}-{k}", aggregate(pipe, 4, "simple", **opts), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def aggregate_metadata_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
