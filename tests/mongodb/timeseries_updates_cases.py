"""Time-series metadata changes, update validation and per-row counts."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import BUCKET, META, TIME, STRICT, WEAK, SIMPLE
from timeseries_measurements_cases import reading, LOGICAL, PHYSICAL
from timeseries_indexes_cases import create, spec

DB = "timeseries_updates"


def docs(n=8):
    return [reading(i, 5 * i, n=i, site={"k": i % 2, "v": 2}) for i in range(n)]


def setup(name, values=None, series=META, **opts):
    return [{"create": name, "timeseries": series, **opts},
            {"insert": name, "documents": docs() if values is None else values}]


def up(query=None, change=None, multi=True, **opts):
    return {"q": query if query is not None else {},
            "u": change if change is not None else {"$inc": {"site.v": 1}},
            "multi": multi, **opts}


def update(name, *statements, **opts):
    return {"update": name, "updates": list(statements), **opts}


def verify(name, label):
    for j, (target, pipe) in enumerate([
        (name, [{"$sort": {"i": 1}}, LOGICAL]),
        (BUCKET + name, [PHYSICAL, {"$sort": {"min.i": 1}}]),
        (name, [{"$project": {"_id": 0, "i": 1}}]),
        (name, [{"$group": {"_id": "$site", "count": {"$sum": 1}}}, {"$sort": {"_id": 1}}]),
    ]):
        yield f"{label}-{j}", aggregate(pipe, j % 3, target), []


def original():
    yield up({"site.k": 1})
    yield up({"site.v": 2}, {"$set": {"site.k": 3, "site.b": -2}})
    yield up({"site.k": 3}, {"$rename": {"site.b": "site.new"}})
    yield up({"site.new": -2}, {"$mul": {"site.new": -3}})
    yield up({"site.v": 3}, {"$min": {"site.k": 0}})
    yield up({"site": {"$exists": True}}, {"$max": {"site.k": 7}})
    yield up({}, {"$set": {"site": {"zone": "north", "k": 1}}})
    yield up({}, {"$set": {"site": {"zone": "north", "k": 1}}})
    yield up({}, {"$unset": {"site": True}})
    yield up({}, {"$unset": {"site": ""}})
    yield up({"site": None}, {"$set": {"site": None}})
    yield up({"site": None}, {"$set": {"site": [1, 2, 3]}})
    yield up({}, {"$push": {"site": 4}})
    yield up({"site": 2}, {"$set": {"site.$": 8}})
    yield up({}, {"$inc": {"site.$[num]": 10}}, arrayFilters=[{"num": {"$gt": 2}}])
    yield up({}, {"$pull": {"site": {"$gt": 14}}})
    yield up({}, {"$addToSet": {"site": {"$each": [1, 3, 5]}}})
    yield up({}, {"$set": {"site": "same"}})


def variants():
    for q in [{}, {"site.k": 0}, {"site": None}, {"site.k": {"$in": [0, 1]}},
              {"$and": [{"site.v": 2}, {"site.k": 0}]}, {"$or": [{"site.k": 0}, {"site.none": 3}]},
              {"$nor": [{"site.k": 1}]}, {"site.missing": {"$exists": False}},
              {"site": {"$eq": {"k": 0, "v": 2}}}, {"site": {"$in": [{"k": 0, "v": 2}]}},
              {"$jsonSchema": {"required": ["site"]}},
              {"$jsonSchema": {"properties": {"site": {"bsonType": "object"}}}},
              {"$comment": "ok"}, {"site.k": {"$not": {"$gte": 1}}}]:
        yield up(q, {"$set": {"site.extra": 1}})
    for h in ["site_1_at_1", {"site": 1, "at": 1}, {"$natural": 1}, {"$natural": -1}, "_id_",
              {"_id": 1}, {"site.k": 1}, "missing", {"n": 1}]:
        yield up({"site.k": 1}, hint=h)
    for u in [{"$unset": {"site.k": ""}}, {"$bit": {"site.k": {"or": 2}}},
              {"$setOnInsert": {"site.k": 12}}, {"$set": {}},
              {"$set": {"site": {"b": 1, "a": 3}}}]:
        yield up({}, u)


def invalid():
    for q in [{"n": 1}, {"_id": 2}, {"at": 0}, {"site_name": "a"}, {"x.site": 1},
              {"$or": [{"site.v": 2}, {"n": 3}]}, {"$expr": True}, {"$where": "false"},
              {"$text": {"$search": "hi"}}, {"$jsonSchema": {"required": ["n"]}},
              {"$bad": 1}, {"site": {"$no": 1}}, {"$and": []}]:
        yield up(q)
    for u in [{}, {"site": "new"}, [{"$set": {"site": "new"}}], {"$inc": {"n": 1}},
              {"$set": {"at": 0}}, {"$rename": {"site.v": "n"}},
              {"$rename": {"n": "site.y"}}, {"$setOnInsert": {"i": 4}},
              {"$set": {"site": 1, "site.x": 2}}, {"$inc": {"site.x": "s"}},
              {"$bad": {"site": 1}}, {"$bad": {"n": 1}}, {"$unset": {"_id": 1}},
              {"$set": {"site.$[i]": 9}}, {"$set": 1}, {"$rename": {"site": 2}}]:
        yield up({"site": None}, u)
    for q in [{}, {"site": 3}, {"n": 2}]:
        for u in [{"n": 3}, [{"$set": {"i": 2}}], {"$set": {"site": 3}}]:
            yield up(q, u, upsert=True)
    yield up({}, sort={"i": 1})


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = []
            for i, statement in enumerate(original()):
                label = f"step{i}"
                records += capture_commands(address, client, DB, [
                    (label, setup("c") if not i else [], update("c", statement, **(STRICT if i % 2 else {}))),
                ])
                records += capture_pipeline(address, client, DB, [], verify("c", label))
            for i, statement in enumerate(variants()):
                name = f"v{i}"
                changes = setup(name) + [create(name, spec({"site.k": 1}, "k"), spec({"n": 1}, "n"))]
                records += capture_commands(address, client, DB, [
                    (name + "-write", changes, update(name, statement)),
                    (name + "-repeat", [], update(name, statement)),
                    (name + "-old", [], {"count": name, "query": {"site.k": 1}, "hint": "k"}),
                ])
                records += capture_pipeline(address, client, DB, [], verify(name, name))
            for i, locale in enumerate([WEAK, SIMPLE, None]):
                name = f"locale{i}"
                values = [reading(j, site={"name": text}) for j, text in enumerate(["cafe", "CAFÉ", "A"] * 2)]
                opts = {"collation": locale} if locale else {}
                stmt = up({"site.name": "CAFE"}, {"$set": {"site.n": 1}}, **opts)
                records += capture_commands(address, client, DB, [
                    (name + "-write", setup(name, values, collation=WEAK), update(name, stmt)),
                ])
                records += capture_pipeline(address, client, DB, [], verify(name, name))
            for j, series in enumerate([META, TIME]):
                name = f"bad{j}"
                records += capture_commands(address, client, DB, (
                    (f"{name}-{i}-{int(multi)}", setup(name, series=series) if i == 0 and not multi else [],
                     update(name, {**stmt, "multi": multi}))
                    for i, stmt in enumerate(invalid()) for multi in [False, True]
                ))
            for ordered in [True, False]:
                name = f"batch{int(ordered)}"
                records += capture_commands(address, client, DB, [
                    (name + "-write", setup(name), update(name, up(), up(multi=False), up({"site.k": 1}),
                                                          up({"n": 0}), up(), ordered=ordered)),
                ])
                records += capture_pipeline(address, client, DB, [], verify(name, name))
            return records
        finally:
            conn.drop_database(DB)


def timeseries_updates_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
