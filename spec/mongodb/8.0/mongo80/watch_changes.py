"""Published concrete write sequences and their document change descriptions."""

from copy import deepcopy
from dataclasses import replace

from . import streams, watch_programs, watch_scope
from .terms import Contains, Elements, IfPresent, Kind, require


PATHS = "-disambiguatedPaths"
EXPANDED = "-showExpandedEvents"
INDEX = {"": (0, 19), PATHS: (0, 1), EXPANDED: (0, 1)}
TRUNCATE = "client.watch_truncate"
PARTS = "client.watch_parts"
WRITES = "client.watch_writes"
RULES = frozenset((TRUNCATE, PARTS, WRITES, watch_scope.EXPANSION))
GLOBAL = "globalCollection0"
COLL = "collection0"


def assign(before, update):
    """A single existing path, either a literal assignment or strict prefix truncation."""
    pipeline = type(update) is list
    require(not pipeline or len(update) == 1, "one pipeline stage")
    stage = update[0] if pipeline else update
    require(set(stage) == {"$set"} and len(stage["$set"]) == 1, "one assignment")
    (path, value), = stage["$set"].items()
    parts = path.split(".")
    require(parts[0] != "_id" and all(p and not p.startswith("$") for p in parts), "mutable path")
    after = deepcopy(before)
    container = after
    typed = []
    ambiguous = False
    for i, part in enumerate(parts):
        numeric = part.isascii() and part.isdigit() and (part == "0" or not part.startswith("0"))
        if type(container) is list:
            require(numeric and int(part) < len(container), "existing array element")
            key = int(part)
        else:
            require(type(container) is dict and part in container, "existing document member")
            ambiguous |= i > 0 and numeric
            key = part
        typed.append(key)
        if i + 1 < len(parts):
            container = container[key]
    old = container[key]
    delta = {"updatedFields": {}, "removedFields": [], "truncatedArrays": []}
    if pipeline:
        require(len(parts) == 1 and type(old) is list and type(value) is list
                and len(value) < len(old) and value == old[:len(value)], "strict unchanged prefix")
        delta["truncatedArrays"].append({"field": path, "newSize": len(value)})
    else:
        require(all(type(n) is int and -(2**31) <= n < 2**31 for n in (old, value)) and old != value,
                "changed int32")
        delta["updatedFields"][path] = value
        if ambiguous:
            delta["disambiguatedPaths"] = {path: typed}
    container[key] = deepcopy(value)
    return after, delta


def modify(c, name, args, before, actor):
    query = args["filter"]
    require(len(query) == 1 and all(type(v) is int and type(before.get(k)) is int and before[k] == v
                                    for k, v in query.items()), "match the single stored row")
    c.offsets.append(len(c.calls))
    delta = None
    if name == "deleteOne":
        require(set(args) == {"filter"}, "delete by equality")
        operation, after = "delete", None
        cmd = {"delete": c.collection, "deletes": [Contains({"q": query, "limit": 1})]}
        c.call("delete_one", args, ("client.delete",), [cmd], reply=Contains({"deletedCount": 1}))
    else:
        rules = ["client.update"]
        if name == "replaceOne":
            require(set(args) == {"filter", "replacement"} and "_id" not in args["replacement"],
                    "replacement retains the id")
            operation = "replace"
            change = args["replacement"]
            after = {"_id": before["_id"], **change}
            require(after != before, "replacement changes the document")
            rules.append("client.replace")
        else:
            require(name == "updateOne" and set(args) == {"filter", "update"}, "one update")
            operation = "update"
            change = args["update"]
            after, delta = assign(before, change)
            if type(change) is list:
                rules.append("client.update_pipeline")
        op = Contains({"q": query, "u": change, "multi": IfPresent(False), "upsert": IfPresent(False)})
        cmd = {"update": c.collection, "updates": [op]}
        c.call(operation + "_one", {"filter": query, "update": change}, tuple(rules), [cmd],
               reply=Contains({"matchedCount": 1, "modifiedCount": 1, "upsertedCount": 0}, ("upsertedId",)))
    if actor == GLOBAL:
        step = c.calls[-1]
        c.calls[-1] = replace(step, request={**step.request, "clientSlot": 1}, rules=(*step.rules, watch_scope.ACTOR))
    return streams.Change(operation, before["_id"], before, after), delta


def delivery(c, change, delta, expanded, first):
    c.offsets.append(len(c.calls))
    ns = {"db": "contract", "coll": c.collection}
    event = streams.event(change, ns, Kind.TOKEN, Kind.LOGICAL_TIME)
    rule = WRITES
    if delta is not None:
        # These published examples explicitly select the update branch.
        event = event.choices[0]
        if expanded:
            require("disambiguatedPaths" in delta, "ambiguous expanded path")
            rule = PARTS
        elif delta["truncatedArrays"]:
            rule = TRUNCATE
        else:
            require("disambiguatedPaths" not in delta, "unambiguous ordinary update")
        event = replace(event, fields={**event.fields, "updateDescription": delta})
    if expanded:
        event = replace(event, fields={**event.fields, "collectionUUID": Kind.UUID},
                        absent=tuple(k for k in event.absent if k != "collectionUUID"))
    event = replace(event, fields={**event.fields, "ns": ns})
    c.stream("change_stream_next", rule, request={"iterateWatch": True}, event=event,
             continuations=Elements(c.continuation(c.cursor), minimum=int(first)))
    c.status()


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "steps"} and type(row["testIndex"]) is int
            and row["testIndex"] in INDEX.get(row["suite"], ()), "published document watch")
    c = watch_programs.Program(row)
    actor = GLOBAL if any(s["actor"] == GLOBAL for s in row["steps"]) else COLL
    if actor == GLOBAL:
        watch_scope.writer(c)
    doc, expanded, reads = None, None, 0
    queue = []
    for step in row["steps"]:
        name, target, args = (step[k] for k in ("name", "actor", "arguments"))
        require(set(step) == {"name", "actor", "arguments"}, "known operation fields")
        if name == "createChangeStream":
            require(target == COLL and set(args) <= {"pipeline", "showExpandedEvents"}
                    and args["pipeline"] == [] and args.get("showExpandedEvents", True) is True,
                    "collection watch with no filter")
            expanded = args.get("showExpandedEvents")
            watch_scope.opening(c, [], "collection", expanded=expanded, check_omission=row["suite"] == EXPANDED)
        elif name == "iterateUntilDocumentOrError":
            require(target == "changeStream0" and not args and queue, "consume a pending event")
            delivery(c, *queue.pop(0), expanded, not reads)
            reads += 1
        elif name == "insertOne":
            require(target == actor and doc is None and not reads and set(args) == {"document"}, "one insert")
            if actor == GLOBAL:
                doc = watch_scope.insert(c, actor, args, 0)
            else:
                c.offsets.append(len(c.calls))
                doc = args["document"]
                c.insert([doc])
            if c.opened:
                queue.append((streams.Change("insert", doc["_id"], None, doc), None))
        else:
            require(target == actor and doc and c.opened and not reads, "one writer before event delivery")
            change, delta = modify(c, name, args, doc, actor)
            queue.append((change, delta))
            doc = change.after
    require(c.opened and not queue, "watch with no undelivered changes")
    rows = [] if doc is None else [doc]
    return watch_scope.readback(c, {GLOBAL: rows})
