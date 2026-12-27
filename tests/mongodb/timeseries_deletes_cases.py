"""Time-series measurement removal, whole buckets and preimages."""
from datetime import timedelta

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, STRICT, WEAK, SIMPLE, SPAN, ROUND
from timeseries_measurements_cases import START, reading
from timeseries_indexes_cases import create, spec
from timeseries_updates_cases import docs, setup, verify

DB = "timeseries_deletes"


def entry(q=None, limit=0, **options):
    return {"q": q if q is not None else {}, "limit": limit, **options}


def delete(name, *statements, **opts):
    return {"delete": name, "deletes": list(statements), **opts}


def fm(name, q=None, **opts):
    return {"findAndModify": name, "query": q if q is not None else {}, "remove": True,
            "fields": {"_id": 1}, **opts}


def filters():
    for q in [{}, {"_id": 3}, {"i": {"$lt": 2}}, {"n": {"$gt": 5}}, {"site.k": 0},
              {"site.k": 1, "n": {"$gte": 3}}, {"_id": {"$in": [1, 4, 7]}},
              {"$and": [{"n": {"$gt": 0}}, {"n": {"$lt": 5}}]},
              {"$or": [{"n": 1}, {"site.k": 0}]}, {"$nor": [{"n": 4}]}, {"missing": None},
              {"at": START + timedelta(seconds=5)}, {"at": {"$lt": START + timedelta(seconds=17)}},
              {"n": {"$mod": [3, 1]}}, {"site.k": {"$type": "number"}},
              {"$expr": {"$gt": ["$n", 3]}}, {"$jsonSchema": {"required": ["n"]}},
              {"n": {"$exists": False}}, {"site": None}]:
        yield q, {}
    for hint in [{"$natural": 1}, {"$natural": -1}, "_id_", "site_1_at_1", {"site": 1, "at": 1},
                 {"_id": 1}, {"n": -1}, {"i": 1}, "i_1", "missing", {"$natural": 2}]:
        yield {"n": {"$gte": 2}}, {"hint": hint}


def errors(name):
    for i, q in enumerate([{"$text": {"$search": "needle"}}, {"$where": "true"},
                           {"$x": 1}, {"i": {"$bad": 4}}, {"$and": []},
                           {"site.k": 10}, {"i": {"$in": [99, 101]}}, {}]):
        for limit in [1, 0]:
            yield f"{name}-{i}-{limit}", [], delete(name, entry(q, limit, hint="unknown"))
            if i < 5:
                yield f"{name}-{i}-{limit}-none", [], delete(name, entry(q, limit))
        yield f"{name}-{i}-fm", [], fm(name, q, hint="bad")
        if i < 5:
            yield f"{name}-{i}-fm-none", [], fm(name, q)
    for i, sort in enumerate([{"n": 1}, {"_id": 1}, {"site": 1}, {"$natural": -1}]):
        for j, q in enumerate([{}, {"_id": 1}]):
            yield f"{name}-fm-sort-{i}-{j}", [], fm(name, q, sort=sort)
    for i, change in enumerate([{"$set": {"site": 1}}, {"$inc": {"n": 1}}, {"site": "x"},
                                [{"$set": {"site.k": "west"}}]]):
        for upsert in [False, True]:
            yield f"{name}-fm-update-{i}-{int(upsert)}", [], {
                "findAndModify": name, "query": {"_id": 0}, "update": change, "upsert": upsert,
            }


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for a, series in enumerate([META, TIME]):
                for i, (q, opts) in enumerate(filters()):
                    for kind in range(3):
                        name = f"s{a}q{i}k{kind}"
                        setup_cmds = setup(name, series=series) + [
                            create(name, spec({"n": -1}, "n"), spec({"i": 1}, "i_1")),
                        ]
                        api = STRICT if i % 2 else {}
                        cmd = (delete(name, entry(q, kind, **opts), **api) if kind < 2
                               else fm(name, q, **opts, **api))
                        records += capture_commands(address, client, DB, [(name, setup_cmds, cmd)])
                        records += capture_pipeline(address, client, DB, [], verify(name, name))
                        records += capture_commands(address, client, DB, [
                            (name + "-n", [], {"count": name, "hint": "n"}),
                            (name + "-i", [], {"count": name, "hint": "i_1"}),
                            (name + "-drop", [], {"drop": name}),
                        ])
                name = f"bad{a}"
                records += capture_commands(address, client, DB, [(name, setup(name, series=series), {"count": name})])
                records += capture_commands(address, client, DB, errors(name))
            for j, series in enumerate([META, TIME, {**META, SPAN: 180, ROUND: 180}]):
                name = f"late{j}"
                values = [reading(i, t, n=9 - i, site="a") for i, t in enumerate([0, 60, 160, 500, 510])]
                values[2]["_id"] = 1
                del values[3]["_id"]
                changes = setup(name, values, series) + [
                    {"insert": name, "documents": [reading(5, 80, site="a", n=44)]},
                ]
                for k, command in enumerate([
                    delete(name, entry({"i": 1})), fm(name, {"_id": 1}),
                    {"insert": name, "documents": [reading(6, 20, site="a", n=3)]},
                    delete(name, entry({}, 1)), delete(name, entry({"_id": {"$exists": False}})),
                    delete(name, entry({"n": {"$lt": 10}})), delete(name, entry()), fm(name),
                ]):
                    tag = f"{name}-{k}"
                    records += capture_commands(address, client, DB, [(tag, changes if not k else [], command)])
                    records += capture_pipeline(address, client, DB, [], verify(name, tag))
            for i, coll in enumerate([WEAK, SIMPLE, None]):
                name = f"locale{i}"
                opts = {"collation": coll} if coll else {}
                records += capture_commands(address, client, DB, [
                    (name + "-del", setup(name, [reading(j, j, site=v, n=v) for j, v in
                                                 enumerate(["Z", "A", "a", "á"] * 2)], collation=WEAK),
                     delete(name, entry({"n": "a"}, **opts))),
                ])
                records += capture_pipeline(address, client, DB, [], verify(name, name))
            for s, series in enumerate([TIME, META]):
                for j, (pattern, index_opts) in enumerate([
                    (None, {}), ({"at": 1}, {}), ({"at": -1}, {}), ({"at": 1, "n": -1}, {}),
                    ({"site": -1, "at": 1}, {}), ({"site": 1, "at": -1}, {}),
                    ({"site": 1, "at": 1}, {"hidden": True}), ({"at": 1}, {"hidden": True}),
                    ({"site": 1, "at": 1, "n": 1}, {}), ({"site.k": 1, "at": 1}, {}),
                    ({"at": 1}, {"partialFilterExpression": {"n": {"$gt": 0}}}),
                ]):
                    name = f"reopen{s}_{j}"
                    values = [reading(i, i * 4, n=i, site="a") for i in range(5)]
                    changes = setup(name, values, series)
                    if s:
                        changes.append({"dropIndexes": name, "index": "*"})
                    if pattern:
                        changes.append(create(name, spec(pattern, **index_opts)))
                    records += capture_commands(address, client, DB, [
                        (name + "-del", changes, delete(name, entry({"n": 1}))),
                        (name + "-ins", [], {"insert": name, "documents": [reading(6, 8, n=6, site="a")]}),
                    ])
                    records += capture_pipeline(address, client, DB, [], verify(name, name))
            for ordered in [True, False]:
                name = f"batch{int(ordered)}"
                records += capture_commands(address, client, DB, [
                    (name + "-delete", setup(name, docs(16)), delete(name, entry({}, 1),
                        entry({"$where": "false"}), entry({"n": {"$gte": 4}}), entry({}, 1), ordered=ordered)),
                ])
                records += capture_pipeline(address, client, DB, [], verify(name, name))
            return records
        finally:
            conn.drop_database(DB)


def timeseries_deletes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
