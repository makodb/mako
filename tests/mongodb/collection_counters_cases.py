"""Per-collection latency, non-tailable scans and cursor accounting."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, capture_cursor_steps, compare_pipeline
from timeseries_catalog_cases import META, BUCKET
from timeseries_measurements_cases import reading

DB = "collection_counters"
LATENCY = {"latencyStats": {"histograms": True}}
QUERY = {"queryExecStats": {}}
BOTH = {**LATENCY, **QUERY}
CLASSES = ("commands", "reads", "writes", "transactions")
REPORT = {"$replaceWith": {
    "fields": {"$map": {"input": {"$objectToArray": "$$ROOT"}, "in": "$$this.k"}},
    "ns": "$ns", "count": "$count", "storage": "$storageStats.count",
    "scans": "$queryExecStats.collectionScans", "keys": {"$map": {
        "input": {"$objectToArray": "$latencyStats"}, "in": "$$this.k"}},
    **{k: {"ops": f"$latencyStats.{k}.ops", "type": {"$type": f"$latencyStats.{k}.latency"},
           "encrypted": f"$latencyStats.{k}.queryableEncryptionLatencyMicros",
           "histogram": {"$type": f"$latencyStats.{k}.histogram"},
           "events": {"$sum": f"$latencyStats.{k}.histogram.count"}}
       for k in CLASSES}}}


def snapshot(name, label, options=BOTH, batch=101):
    return label, aggregate([{"$collStats": options}, REPORT], batch, name), []


def options(name):
    for i, opts in enumerate([
        {}, LATENCY, QUERY, BOTH, {"latencyStats": {}}, {"latencyStats": {"histograms": False}},
        {"latencyStats": None, **QUERY}, {**BOTH, "count": {}}, {**BOTH, "storageStats": {}},
        {**BOTH, "count": {}, "storageStats": {}}, {**QUERY, "count": {}}, {**LATENCY, "count": {}},
        {"queryExecStats": {"field": 1}}, {"queryExecStats": 1}, {"queryExecStats": None},
        {"latencyStats": 3}, {"latencyStats": {"histograms": True, "bad": 3}},
        {"latencyStats": {"bad": 3, "histograms": 1}}, {"queryExecStats": False},
        *({"latencyStats": {"histograms": v}} for v in [None, "1", 1, 0, 1.5, [], {}]),
    ]):
        yield snapshot(name, f"{name}-option{i}", opts)


def sequence(name, series):
    for i, query in enumerate([{}, {"_id": 1}, {"n": {"$lt": 7}}, {"_id": {"$gt": 1}}, {"missing": 2}]):
        yield f"find{i}", {"find": name, "filter": query, "projection": {"_id": 1},
                           "batchSize": i % 3 + 1, "sort": {"_id": 1}}, True
        yield f"count{i}", {"count": name, "query": query}, False
        yield f"distinct{i}", {"distinct": name, "query": query, "key": "site"}, False
        yield f"agg{i}", aggregate([{"$match": query}, {"$sort": {"_id": 1}}, {"$count": "n"}],
                                    0 if i % 2 == 0 else 101, name), True
    yield "index", {"createIndexes": name, "indexes": [{"key": {"n": 1}, "name": "n_1"}]}, False
    for j, hint in enumerate([{}, {"hint": "n_1"}, {"hint": {"$natural": 1}}]):
        yield f"indexed{j}", {"find": name, "filter": {"n": 1}, "projection": {"_id": 1}, **hint}, True
        yield f"count-key{j}", {"count": name, "query": {"n": 1}, **hint}, False
    yield "drop-index", {"dropIndexes": name, "index": "n_1"}, False
    if not series:
        yield "updates", {"update": name, "updates": [
            {"q": {"n": n}, "u": {"$inc": {"n": 1}}, "multi": True} for n in [1, 3, 6]]}, False
    yield "deletes", {"delete": name, "deletes": [
        {"q": {"n": 3}, "limit": 1}, {"q": {"n": 10}, "limit": 0}]}, False
    yield "drop", {"drop": name}, False
    yield "replace", {"create": name, **({"timeseries": META} if series else {})}, False


def capture(address, client):
    records = []

    def run_cases(cases, actions=()):
        records.extend(capture_pipeline(address, client, DB, list(actions), cases))

    with client(address) as conn:
        conn.drop_database(DB)
        try:
            # Dropping a database can retain namespace statistics for views and
            # absent collections. Reset them with physical collections first.
            reset = [op for ns in ["missing", "view", "series", "subset"]
                     for op in ({"create": ns}, {"drop": ns})]
            run_cases(options("missing"), reset)
            run_cases(options("view"), [{"create": "view", "viewOn": "left", "pipeline": []}])
            docs = [reading(i, i, n=i, site="a") for i in range(7)]
            for name, flags in [("plain", {}), ("series", {"timeseries": META})]:
                run_cases([snapshot(name, name + "-new")], [{"create": name, **flags}])
                run_cases([snapshot(name, name + "-written")], [{"insert": name, "documents": docs}])
                if flags:
                    run_cases([snapshot(BUCKET + name, "bucket-start")])
                for label, operation, cursor in sequence(name, bool(flags)):
                    label = name + "-" + label
                    if cursor:
                        run_cases([(label, operation, [])])
                    else:
                        records.extend(capture_commands(address, client, DB, [(label, [], operation)]))
                    metric = LATENCY if label == name + "-drop" else BOTH
                    run_cases([snapshot(name, label + "-stats", metric)])
                    if flags:
                        run_cases([snapshot(BUCKET + name, label + "-bucket", metric)])
                run_cases(options(name))
            run_cases([snapshot(BUCKET + "series", "physical", QUERY)])
            source = "base"
            view = "subset"
            run_cases([snapshot(source, "base-new"), snapshot(view, "subset-new", LATENCY)], [
                {"create": source}, {"insert": source, "documents": docs},
                {"create": view, "viewOn": source, "pipeline": [{"$match": {"i": {"$lt": 5}}}]}])
            for label, operation, cursor in sequence(view, False):
                if label == "index":
                    break
                if cursor:
                    run_cases([("subset-" + label, operation, [])])
                else:
                    records.extend(capture_commands(address, client, DB, [("subset-" + label, [], operation)]))
                run_cases([snapshot(view, "subset-" + label + "-stats", LATENCY),
                           snapshot(source, "base-" + label)])
            for i, batch in enumerate([1, 0, 5, 0]):
                run_cases([snapshot("plain", f"batch{i}", BOTH, batch)])
            for j, tailable in enumerate([False, True]):
                name = "tail" + str(j)
                setup = [{"create": name, "capped": True, "size": 8192},
                         {"insert": name, "documents": docs}]
                find = {"find": name, "batchSize": 0, "tailable": tailable}
                records.extend(capture_cursor_steps(address, client, DB, [
                    (name, setup, find, [([], {"batchSize": 2}), ([], {"batchSize": 2})]),
                ]))
                run_cases([snapshot(name, name + "-scan", QUERY)])
            for j, cmd in enumerate([
                {"find": source, "filter": {"$unknown": 1}}, {"find": source, "bad": 1},
                {"count": source, "query": {"$unknown": 1}},
                aggregate([{"$match": {"$unknown": 1}}], source=source),
                {"distinct": source, "key": "n", "query": {"$unknown": 1}},
                {"dropIndexes": source, "index": "absent"},
            ]):
                records.extend(capture_commands(address, client, DB, [(f"error{j}", [], cmd)]))
                run_cases([snapshot(source, f"error{j}-stats")])
            key = {"createIndexes": source, "indexes": [{"key": {"i": 1}, "name": "i_1"}]}
            for j, action in enumerate([key, key, {"collStats": source}, {"listIndexes": source},
                                       {"explain": {"find": source}}, {"explain": {"count": source}},
                                       {"explain": {"find": view}}, {"dataSize": DB + "." + source}]):
                run_cases([snapshot(source, f"command{j}"), snapshot(view, f"command{j}-view", LATENCY)], [action])
            def insert(i, target=0):
                return {"insert": target, "document": {"_id": i}}

            update = {"update": 0, "filter": {"_id": 2}, "updateMods": {"$set": {"i": 7}}}
            delete = {"delete": 0, "filter": {"_id": 3}, "multi": False}
            targets = ["west", "east"]
            run_cases([snapshot("west", "bulk-new")], [{"create": name} for name in targets])
            for j, ops in enumerate([
                [insert(1), insert(2), insert(3)],
                [insert(4), insert(5, 1), insert(6)],
                [insert(4), insert(7), update],
                [insert(4), insert(7), update],
                [update, update, update],
                [update, delete, update, delete, insert(8), insert(9)],
                [insert(10), insert(11), update, insert(12)],
            ]):
                command = {"bulkWrite": 1, "ops": ops, "ordered": j != 3, "cursor": {},
                           "nsInfo": [{"ns": DB + "." + name} for name in targets]}
                records.extend(capture_pipeline(address, client, "admin", [], [(f"bulk{j}", command, [])]))
                run_cases([snapshot(name, f"bulk{j}-{name}") for name in targets])
            for j, ordered in enumerate([True, False]):
                command = {"update": "west", "ordered": ordered, "updates": [
                    {"q": {}, "u": {"$unknown": {"n": 1}}},
                    {"q": {"_id": 4}, "u": {"$set": {"n": 1}}}]}
                records.extend(capture_commands(address, client, DB, [(f"bad-update{j}", [], command)]))
                run_cases([snapshot("west", f"bad-update{j}-stats")])
            return records
        finally:
            conn.drop_database(DB)


def collection_counters_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
