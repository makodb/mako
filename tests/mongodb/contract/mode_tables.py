"""Identify write effect cases in the two published named-mode command tables."""

from collections import Counter
import re


DIRECT = "release/jstests/replsets/commands_that_write_accept_wc.js"
ROUTED = "release/jstests/sharding/commands_that_write_accept_wc_shards.js"


def parse(source, text):
    if source not in (DIRECT, ROUTED):
        raise ValueError("unknown write concern command table")
    routed = source == ROUTED
    profile = "two-shards" if routed else "replica"
    pattern = re.compile(r"^commands\.push\(\{\n(.*?)^\}\);", re.M | re.S)
    cases = set()
    for match in pattern.finditer(text):
        body = match[1]
        line = text.count("\n", 0, match.start()) + 1
        if not (request := re.match(r"    req: \{\s*(\w+):", body)):
            raise ValueError(f"unknown command at {source} line {line}")
        name = request[1]
        split = "shardCollectionWithChunks(st, coll)" in body
        written = re.findall(r"^    isExpectedToWriteOnWriteConcernFailure: (true|false),$", body, re.M)
        if len(written) != int(routed) or "confirmFunc:" not in body:
            raise ValueError(f"missing concern effect at {source} line {line}")
        action = name
        if name == "findAndModify":
            action = "pipeline" if "update: [" in body else "change"
        elif name == "renameCollection":
            action = "rename"
        elif name == "createIndexes" and split:
            action = "indexes"
        elif routed and name == "aggregate":
            action = "out_local" if not split else "out_target" if "$match: {x: -3}" in body else "out_all"
        elif routed and name == "mapReduce":
            action = "merge" if 'merge: "foo"' in body else "map"
            if (action == "merge") != ("sharded: true" in body):
                raise ValueError("unknown merge target")
            action += "_all" if split else "_local"
            if 'db: "other"' in body:
                action += "_cross"
        if action in cases or not (routed or "cmd.confirmFunc();" in text.partition("function testInvalidWriteConcern")[2]):
            raise ValueError(f"ambiguous write concern case {action}")
        cases.add(action)
        yield name, {"source": source, "line": line, "profile": profile, "case": action,
                     "shardedInput": split, "writesOnUnknown": not routed or written == ["true"]}
    if len(cases) != text.count("commands.push(") or len(cases) != (18 if routed else 8):
        raise ValueError("incomplete write concern command table")


def attach(commands, docs):
    entries = {row["command"]: row["writeConcern"] for row in commands if not row["removed"]}
    for path in (DIRECT, ROUTED):
        for name, case in parse(path, docs[path]):
            entries[name].setdefault("modes", []).append(case)


def witness(plan, name, spec, missing):
    """Validate the request and postcondition independently of the verdict."""
    import matrix
    from mongo80.terms import Contains, Number

    index, = [i for i, step in enumerate(plan.steps) if "writeConcern" in step.request]
    operation = plan.steps[index]
    request, result = operation.request, operation.expect
    if (operation.command != name or plan.profile != spec["profile"]
            or request["writeConcern"]["w"] != ("invalid" if missing else "majority")):
        raise ValueError("wrong write concern request")
    source_db = request["$db"]
    source = source_db + "." + request[name] if type(request[name]) is str else None
    sharded = any(s.request.get("shardCollection") == source for s in plan.steps[:index]) if source else False
    if sharded != spec["shardedInput"]:
        raise ValueError("wrong input placement for write concern")
    if name == "findAndModify" and (spec["case"] == "pipeline") != (type(request.get("update")) is list):
        raise ValueError("wrong findAndModify update form")
    readers = [(i + 1, s) for i, s in enumerate(plan.steps)
               if i > index and s.command in ("find", "listIndexes")]
    if not readers:
        raise ValueError("missing write concern observation")
    routed = spec["source"] == ROUTED
    output = name in ("aggregate", "mapReduce")
    failed = missing and routed and output
    if matrix.outcome(result) != ("error" if failed else "ok"):
        raise ValueError("incorrect named mode envelope")
    if not failed:
        if missing and name != "renameCollection":
            problem = result.fields.get("writeConcernError")
            code = 64 if name == "insert" and sharded else 79
            if type(problem) is not Contains or problem.fields.get("code") != Number(code, True):
                raise ValueError("missing mode error")
        elif "writeConcernError" not in result.absent:
            raise ValueError("unconfirmed write acknowledgment")
    if output:
        destination = request["pipeline"][-1]["$out"] if name == "aggregate" else request["out"]
        out = destination if type(destination) is dict else {"replace": destination}
        target = out.get("merge", out.get("replace"))
        db = out.get("db", source_db)
        if (spec["case"].endswith("_cross") != (db != source_db)
                or spec["case"].startswith("merge_") != ("merge" in out)):
            raise ValueError("wrong map-reduce output target")
        rows, = [s.expect.fields["cursor"].fields["firstBatch"] for _, s in readers
                 if s.request.get("find") == target and s.request["$db"] == db
                 and "partition.resident" not in s.rules]
        applied = not missing or spec["writesOnUnknown"]
        if type(rows) is not list or (len(rows) > int("merge" in out)) != applied:
            raise ValueError("incorrect output after write concern")
    return {"history": plan.name, "request": index + 1, "observations": [i for i, _ in readers]}


def bind(entries, plans):
    from mongo80 import named_concerns, routed_concerns
    from mongo80.terms import same_pattern

    by_name = {p.name: p for p in plans}
    counts = Counter()
    for name, entry in entries.items():
        for spec in entry.get("writeConcern", {}).get("modes", ()):
            direct = spec["source"] == DIRECT
            counts["replica" if direct else "router"] += 1
            spec["checks"] = {}
            for missing in (False, True):
                model = named_concerns.direct if direct else routed_concerns.history
                expected = model(spec["case"], missing)
                plan = by_name.get(expected.name)
                if not plan:
                    continue
                if not same_pattern(plan, expected):
                    raise ValueError(f"unexpected write concern history {plan.name}")
                kind = "unknown" if missing else "majority"
                spec["checks"][kind] = witness(plan, name, spec, missing)
                counts[kind] += 1
            counts["paired"] += len(spec["checks"]) == 2
    return dict(sorted(counts.items()))
