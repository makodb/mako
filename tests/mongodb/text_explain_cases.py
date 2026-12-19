"""Native text plans and execution counters, compared independently of timing and server identity."""
from bson import BSON
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import KEY, TEXT, index
from text_options_cases import rows
from text_query_cases import BY_ID, CASE, DIACRITIC, LANG, MATCH, RANK, SCORE, SCORED, find, query, seed

DB = "native_text_explain"


def normalize(db, command, reply):
    if "queryPlanner" not in reply:
        return
    assert reply["explainVersion"] == "1" and reply["ok"] == 1
    planner = reply["queryPlanner"]
    nested = command["explain"]
    assert planner["namespace"] == f"{db.name}.{next(iter(nested.values()))}"
    if "parsedQuery" in planner:
        assert planner["indexFilterSet"] is False
    assert isinstance(planner["rejectedPlans"], list)
    assert planner["winningPlan"]["isCached"] is False
    assert isinstance(planner["optimizationTimeMillis"], int) and planner["optimizationTimeMillis"] >= 0
    expected = {**command["explain"], "$db": db.name}
    write = next(iter(nested)) in {"update", "delete", "findAndModify", "findandmodify"}
    if not write:
        assert BSON.encode(reply["command"]) == BSON.encode(expected), (reply["command"], expected)

    def stage(node):
        result = {}
        for key, value in node.items():
            # Local engine accounting differs in scheduling, elapsed time and allocated bytes.
            if key in ("executionTimeMillisEstimate", "works", "advanced", "needTime", "needYield",
                       "saveState", "restoreState", "totalDataSizeSorted", "spilledDataStorageSize"):
                assert isinstance(value, int) and value >= 0
                continue
            if key == "inputStage":
                value = stage(value)
            if key == "inputStages":
                value = [stage(child) for child in value]
            result[key] = value
        return result

    normalized = {}
    if write:
        # findAndModify serializes its parsed options in a canonical order.
        normalized["command"] = reply["command"]
    if "parsedQuery" in planner:
        normalized["parsedQuery"] = planner["parsedQuery"]
    normalized["winningPlan"] = stage(planner["winningPlan"])
    if planner["rejectedPlans"]:
        normalized["rejectedPlans"] = [stage(plan) for plan in planner["rejectedPlans"]]
    if "executionStats" in reply:
        execution = reply["executionStats"]
        assert isinstance(execution["executionTimeMillis"], int)
        if not execution["executionSuccess"]:
            assert (write or "aggregate" in nested) and isinstance(execution["errorMessage"], str)
            for key in ("executionSuccess", "errorCode", "errorMessage", "failed"):
                if key in execution:
                    normalized[key] = execution[key]
        for key in ("nReturned", "totalKeysExamined", "totalDocsExamined"):
            normalized[key] = execution[key]
        normalized["executionStages"] = stage(execution["executionStages"])
        if command.get("verbosity", "allPlansExecution") == "allPlansExecution":
            if execution["allPlansExecution"]:
                normalized["allPlansExecution"] = []
                for trial in execution["allPlansExecution"]:
                    assert isinstance(trial["score"], float) and trial["score"] >= 0
                    assert trial["executionTimeMillisEstimate"] >= 0
                    entry = {key: trial[key] for key in ("nReturned", "totalKeysExamined",
                                                        "totalDocsExamined", "score")}
                    entry["executionStages"] = stage(trial["executionStages"])
                    normalized["allPlansExecution"].append(entry)
    reply.clear()
    reply.update(normalized)


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, opts in [
        ("books", {}), ("plain", None), ("hidden", {"hidden": True}),
        ("prefix", {"key": {"tag": 1, **KEY}}),
        ("multi", {"key": {**KEY, "body": TEXT}, "weights": {"body": 4}}),
        ("legacy", {"textIndexVersion": 2, "default_language": "en"}),
        ("suffix", {"key": {**KEY, "category": 1, "t": -1}}),
        ("partial", {"partialFilterExpression": {"tag": 1}}),
        ("allFields", {"key": {"$**": TEXT}}),
    ]:
        yield from seed(name, list(rows()), opts)
    yield from seed("single", [{"_id": 1, "title": "blue"}], {})
    yield "empty", [], index("empty")


def predicates():
    for phrase in ["blue", "blue sky", "blue -sky", "the", "-red", "blue blue", '"blue sky"',
                   'blue -"blue sky"', "invisible", "blue sky light", '"The BLUE" -RED', 'Blue "sky" "sky"',
                   "Café", "trees -sailing", "blue,red", "blue sky -red", ""]:
        yield query(phrase)
    for opts in [{CASE: True}, {DIACRITIC: True}, {LANG: "fr"}, {LANG: "none"},
                 {LANG: "unknown"}, {CASE: True, DIACRITIC: True}]:
        yield query('Blue Café "SKY Blue" -"BLUE sky" -Lakes', **opts)


def requests():
    for name in ["books", "prefix", "multi", "legacy", "allFields"]:
        for i, predicate in enumerate(predicates()):
            if name == "prefix":
                predicate = {"tag": 1, **predicate}
            for j, options in enumerate([{}, {"projection": SCORED}, {"sort": RANK, "limit": 2}]):
                yield f"terms-{name}-{i}-{j}", find(name, predicate, **options)
    for name in ["books", "prefix"]:
        for i, predicate in enumerate([
            MATCH, query("blue sky"), query("blue -sky"), query("the"), {**MATCH, "category": 1},
            {**MATCH, "_id": {"$gte": 3}}, {**MATCH, "category": 0, "body": "sky"},
        ]):
            if name == "prefix":
                predicate = {**predicate, "tag": 1}
            for j, options in enumerate([
                {"skip": 1}, {"limit": 2}, {"skip": 1, "limit": 3}, {"sort": BY_ID}, {"sort": RANK},
                {"projection": BY_ID}, {"projection": {"title": 1, "_id": 0}}, {"projection": {"title": 0}},
                {"projection": SCORED, "sort": BY_ID}, {"projection": SCORED, "skip": 1, "limit": 2},
                {"projection": BY_ID, "sort": BY_ID}, {"projection": BY_ID, "sort": BY_ID, "limit": 2},
                {"projection": SCORED, "sort": RANK, "skip": 1, "limit": 3},
                {"projection": {"rank": {"$multiply": [SCORE, 3]}}, "sort": RANK},
            ]):
                # An unsorted TEXT_OR with a limit may test a different number of
                # documents before its final accepted row on each execution.
                if "limit" in options and "sort" not in options and options.get("projection") == SCORED and i >= 2:
                    continue
                yield f"page-{name}-{i}-{j}", find(name, predicate, **options)
    for phrase in ["blue", "blue sky", "blue -sky", "absent", "the"]:
        for i, filt in enumerate([
            {"category": 1}, {"t": {"$gte": 43}}, {"category": 1, "t": 47},
            {"category": {"$in": [0, 1]}}, {"t": {"$gt": 40, "$lt": 48}},
            {"category": {"$ne": 1}}, {"category": None}, {"category": {"$exists": True}},
            {"t": {"$lte": 45}, "body": "blue"}, {"t": 49, "tag": 1},
        ]):
            for j, opts in enumerate([{}, {"projection": SCORED}, {"sort": RANK, "skip": 1, "limit": 3}]):
                yield f"tail-{phrase}-{i}-{j}", find("suffix", {**query(phrase), **filt}, **opts)
    for name in ["books", "prefix", "partial", "single", "empty"]:
        for i, options in enumerate([
            {}, {"returnKey": True}, {"returnKey": True, "sort": BY_ID, "limit": 2, "skip": 1},
            {"returnKey": True, "projection": SCORED}, {"returnKey": True, "sort": RANK},
            {"sort": RANK, "limit": 4, "projection": SCORED}, {"projection": SCORED, "skip": 1},
        ]):
            for j, base in enumerate([MATCH, query("blue sky"), {**MATCH, "_id": {"$in": []}}]):
                filt = {**base, "tag": 1} if name in ("prefix", "partial") else base
                yield f"result-{name}-{i}-{j}", find(name, filt, **options)
    for name in ["missing", "plain", "hidden", "prefix", "books"]:
        for i, options in enumerate([{}, {"hint": "search"}, {"projection": SCORED, "sort": RANK}]):
            yield f"plan-{name}-{i}", find(name, **options)


def commands():
    for case, command in requests():
        for i, verbosity in enumerate(["queryPlanner", "executionStats", "allPlansExecution"]):
            if i == 2 and not case.startswith("plan-"):
                continue
            yield f"{case}-{i}", [], {"explain": command, "verbosity": verbosity}


def by_suffix():
    for case, command in requests():
        if command["find"] == "suffix" and case.endswith("-0"):
            yield f"rows-{case}", {**command, "projection": SCORED, "sort": RANK, "batchSize": 1}, []


def changes():
    for i, predicate in enumerate([
        {"category": 1}, {"t": {"$gt": 41, "$lte": 46}},
        {"category": {"$in": [0, 1]}, "t": {"$lte": 43}},
    ]):
        filt = {**query("blue sky"), **predicate}
        yield f"count-{i}", [], {"count": "suffix", "query": filt}
        yield f"distinct-{i}", [], {"distinct": "suffix", "key": "_id", "query": filt}
        yield f"move-{i}", [], {"update": "suffix", "updates": [
            {"q": filt, "u": {"$inc": {"t": -1, "moved": 1}}, "multi": True},
        ]}
        yield f"remove-{i}", [], {"delete": "suffix", "deletes": [{"q": filt, "limit": 0}]}
        yield f"remaining-{i}", [], {"distinct": "suffix", "key": "_id"}


def capture(address, client):
    records = (capture_commands(address, client, DB, setup())
               + capture_commands(address, client, DB, commands(), normalize=normalize)
               + capture_pipeline(address, client, DB, [], by_suffix())
               + capture_commands(address, client, DB, changes()))
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_explain_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as conn:
            try:
                books = conn[DB].books
                books.insert_many(list(rows()))
                books.create_index([("title", TEXT), ("category", 1)], name="books_text")
                filt = {**MATCH, "category": 1}
                plan = books.find(filt, SCORED).sort(list(RANK.items())).explain()
                stats = plan["executionStats"]
                assert stats["nReturned"] == stats["totalDocsExamined"] == 6
                assert stats["totalKeysExamined"] == 12
                stage = plan["queryPlanner"]["winningPlan"]["inputStage"]
                assert stage["stage"] == "SORT"
                assert stage["inputStage"]["stage"] == "TEXT_MATCH"
                assert stage["inputStage"]["inputStage"]["stage"] == "TEXT_OR"
            finally:
                conn.drop_database(DB)
    return checks + 5
