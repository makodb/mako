"""Read commands and write selection using geospatial proximity indexes."""
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from geo_indexes_cases import PLANE, SPHERE, create
from geo_predicates_cases import ORIGIN
from near_find_cases import ANCHOR, CENTER, MAX, META, NEAR, PICK, SPHERICAL, TYPES, documents, near, valid

DB = "geo_near_commands"
MARK = {"$inc": {"marked": 1}}
DESC = {"_id": -1}


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, kind in TYPES[1:]:
        yield f"seed-{name}", [], {"insert": name, "documents": documents(kind == SPHERE)}
        if kind:
            yield f"index-{name}", [], create(name, kind)


def commands():
    for name, kind in TYPES:
        for n, (op, center) in enumerate(valid(kind)):
            base = near(op, center)
            for j, predicate in enumerate([
                base, {**base, "tag": 1}, {**base, "_id": {"$in": [2, 3, 8]}},
                near(op, ANCHOR if kind == SPHERE and op == NEAR else center, (MAX, 0)),
                {**base, "tag": 4},
            ]):
                label = f"{name}-{n}-{j}"
                count = {"count": name, "query": predicate}
                distinct = {"distinct": name, "key": "_id", "query": predicate}
                update = {"q": predicate, "u": MARK}
                modify = {"findAndModify": name, "query": predicate, "update": MARK}
                for i, opts in enumerate([{}, {"skip": 1, "limit": 2}, {"hint": "g"}, {"hint": "_id_"}]):
                    yield f"count-{label}-{i}", [], {**count, **opts}
                for key in ["_id", "tag"]:
                    yield f"distinct-{label}-{key}", [], {**distinct, "key": key}
                for i, opts in enumerate([{}, {"multi": True}, {"sort": DESC}, {"hint": "g"}, {"hint": "_id_"}]):
                    yield f"update-{label}-{i}", [], {"update": name, "updates": [{**update, **opts}]}
                for i, opts in enumerate([{}, {"sort": DESC}, {"hint": "g"}, {"fields": META, "new": True}]):
                    yield f"modify-{label}-{i}", [], {**modify, **opts}
    for name, kind in TYPES:
        for n, (op, center) in enumerate(valid(kind)):
            filt = near(op, center)
            for remove in [True, False]:
                label = f"{name}-{n}-{remove}"
                if remove:
                    yield f"remove-{label}", [], {"findAndModify": name, "query": filt, "remove": True}
                else:
                    yield f"delete-one-{label}", [], {"delete": name, "deletes": [{"q": filt, "limit": 1}]}
                yield f"remaining-{label}", [], {"distinct": name, "key": "_id"}
        yield f"delete-all-{name}", [], {"delete": name, "deletes": [{"q": near(SPHERICAL), "limit": 0}]}


def final_rows():
    for name, _ in TYPES:
        yield f"end-{name}", {"find": name, "sort": PICK}, []


def capture(address, client):
    return (capture_commands(address, client, DB, setup())
            + capture_commands(address, client, DB, commands())
            + capture_pipeline(address, client, DB, [], final_rows()))


def near_commands_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        for options in [{}, {"server_api": ServerApi("1", strict=True)}]:
            with client(address, **options) as connection:
                places = connection[DB].driver
                places.drop()
                places.insert_many(documents(True))
                places.create_index([("loc", SPHERE)])
                f = near(NEAR, CENTER)
                assert [v["_id"] for v in places.find(f).batch_size(1).limit(3)] == [3, 5, 12]
                assert places.find_one(near(SPHERICAL, ORIGIN), META)["where"] == ORIGIN
                assert places.find_one_and_update(f, MARK)["_id"] == 3
                assert places.find_one_and_delete(f)["_id"] == 3
                assert places.delete_one(f).deleted_count == 1
                assert places.find_one(f)["_id"] == 12
                assert places.update_many(f, MARK).modified_count == 12
                if options:
                    try:
                        places.distinct("tag", f)
                        raise AssertionError("distinct accepted in strict API v1")
                    except OperationFailure as err:
                        assert err.code == 323
                else:
                    assert sorted(places.distinct("tag", f)) == [0, 1]
    return checks + 16
