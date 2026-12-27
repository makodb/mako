"""Mixed writes, cursor batches and error ordering on time-series collections."""
from aggregation_replay import capture_commands, capture_cursor_steps, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, STRICT
from timeseries_indexes_cases import create, spec
from timeseries_updates_cases import docs, setup, verify
from timeseries_measurements_cases import reading

DB = "timeseries_bulk"


def up(ns=0, q=None, multi=True, change=None, **opts):
    return {"update": ns, "filter": {} if q is None else q, "multi": multi,
            "updateMods": {"$inc": {"site.v": 1}} if change is None else change, **opts}


def remove(ns=0, q=None, multi=True, **opts):
    return {"delete": ns, "filter": {} if q is None else q, "multi": multi, **opts}


def add(ns, i, **opts):
    return {"insert": ns, "document": reading(i, i * 5, n=i, site={"k": i % 2, "v": 2}, **opts)}


def groups():
    yield [up(q={"site.k": 1}), up(q={"site.v": 2}, change={"$set": {"site.k": 0}}),
           remove(q={"n": {"$gt": 5}}), remove(q={"i": 4}, multi=False), up()]
    yield [up(), remove(q={"n": -1}), up(multi=False), remove(q={"n": {"$lt": 2}}), up()]
    yield [add(0, 8), add(0, 9), add(0, 10), remove(q={"i": 3}), up(q={"site.k": 0})]
    yield [add(0, 8), {"insert": 0, "document": {"_id": 50}}, add(0, 9), up(), remove()]
    yield [up(q={"n": 1}), up(upsert=True), up(change=[{"$set": {"site": 7}}]),
           up(change={"$set": {"n": 0}}), up(), remove(multi=False)]
    yield [remove(q={"n": {"$gt": 2}}, multi=False, hint={"n": -1}), up(hint="site_k"),
           remove(q={"i": 4}, hint="missing"), up(hint="missing"), remove(q={"site.k": 0})]
    yield [up(1), remove(1, {"n": 1}), add(0, 8), up(), remove(1), remove(0, {"i": 3})]
    yield [add(2, 8), up(2), add(0, 8), up(1), remove(2), remove(0, {"n": 3}), up()]
    yield [up(), remove(q={"$where": "true"}), remove(q={"$and": []}), up(q={"$expr": True}), remove()]
    yield [add(0, 8), remove(), add(0, 9), add(0, 10), up(), up(q={"site.k": 0}), remove(multi=False)]
    yield [up(q={"site.k": 0}, change={"$inc": {"site.v": 0}}), up(q={"site.k": 11}),
           remove(q={"i": 44}), remove(multi=False), remove(q={"i": 7})]


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for index, ops in enumerate(groups()):
                for mode in range(4):
                    name = f"b{index}m{mode}"
                    tables = [name, name + "time", name + "reg"]
                    setup_cmds = setup(name, series=META) + [
                        create(name, spec({"n": -1}, "n"), spec({"site.k": 1}, "site_k")),
                        *setup(tables[1], docs(4), TIME), {"create": tables[2]},
                    ]
                    records += capture_commands(address, client, DB, [
                        (name + "-setup", setup_cmds, {"count": name})])
                    cmd = {"bulkWrite": 1, "ops": ops, "nsInfo": [{"ns": DB + "." + n} for n in tables],
                           "ordered": mode % 2 == 0, "errorsOnly": mode >= 2,
                           "cursor": {"batchSize": mode}, **(STRICT if index % 2 else {})}
                    # One strict continuation intentionally omits the API parameters.
                    api = STRICT if index % 2 and index != 1 else {}
                    steps = [([], {"batchSize": size, **api}) for size in [1, 2, 2, 4]]
                    records += capture_cursor_steps(address, client, "admin", [(name, [], cmd, steps)])
                    for table in tables[:2]:
                        records += capture_pipeline(address, client, DB, [], verify(table, table))
                    records += capture_commands(address, client, DB, [
                        (name + "-n", [], {"count": name, "hint": "n"}),
                        (name + "-k", [], {"count": name, "hint": "site_k"}),
                        (name + "-ordinary", [], {"count": tables[2]}),
                    ])
            return records
        finally:
            conn.drop_database(DB)


def timeseries_bulk_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
