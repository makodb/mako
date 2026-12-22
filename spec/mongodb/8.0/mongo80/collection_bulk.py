"""C collection bulks translate to contiguous groups of ordinary writes."""

from copy import deepcopy
from dataclasses import replace
from itertools import groupby

from . import bulk_client, descriptions, stable_client, writes
from .client import Call, Client, ClientHistory, PublishedCall, event, with_write_reply
from .session_client import SessionClient
from .terms import Contains, Kind, Long, OneOf, require


PREFIX = "mongoc_bulk_operation_"
CREATE = "mongoc_collection_create_bulk_operation_with_opts"
EXAMPLE = "client.collection_example_choice"
INVALID = {"invalidArgument": True, "message": Kind.NONEMPTY}
CLEAN = ("invalidArgument", "message")
METHODS = {
    "insert": "insert", "replace_one": "update", "update_one": "update",
    "update_many": "update", "remove_one": "delete", "remove_many": "delete",
}
ARRAYS = {"insert": "documents", "update": "updates", "delete": "deletes"}
APPLY = {"insert": writes.insert, "update": writes.update, "delete": writes.delete}
COUNTS = {"deletedCount": "nRemoved", "insertedCount": "nInserted", "matchedCount": "nMatched",
          "modifiedCount": "nModified", "upsertedCount": "nUpserted"}


def unified_result(reply):
    """Project a nonempty acknowledged C reply into the published result."""
    fields = reply.fields
    require(set(COUNTS.values()) <= fields.keys(), "five collection counters")
    require("upserted" in fields or "upserted" in reply.absent, "constrained upsert identifiers")
    result = {key: fields[name] for key, name in COUNTS.items()}
    ids = {}
    for item in fields.get("upserted", []):
        position = item.fields["index"]
        require(type(position) is int and 0 <= position < 2**32 and str(position) not in ids,
                "unique upsert position")
        ids[str(position)] = item.fields["_id"]
    require(len(ids) == result["upsertedCount"], "every upsert has a document identifier")
    return {**result, "upsertedIds": ids}


class CollectionBulk(SessionClient):
    def __init__(self, name, *, ordered=True, direct=False, session=False, local=False, omit=None):
        super().__init__("cb_" + name)
        require(omit is None or direct and local and omit in ("client", "collection", "database"),
                "only local binding failures")
        require(not session or not local, "session setup requires an endpoint")
        self.ordered = ordered
        self.local = local
        self.complete = not omit
        self.executed = False
        self.operations = []
        self.comment = None
        self.let = {}
        self.bypass = False
        if not local:
            self.calls.extend(descriptions.select_id(write=True))
        if session:
            self.start()
        if direct:
            self.record("new", "batch", {"ordered": ordered}, created=True)
            for key, value in (("client", None), ("database", "contract"), ("collection", self.collection),
                               ("write_concern", 1)):
                if key != omit:
                    self.record("set_" + key, "batch", {} if value is None else {"value": value})
        else:
            opts = {"ordered": ordered, "writeConcern": {"w": 1}}
            self.record(CREATE, "batch", {"collection": self.collection, "opts": opts}, created=True)
        if session:
            self.record("set_client_session", "batch")
        if self.complete:
            for key, value in (("collection", self.collection), ("database", "contract"), ("write_concern", 1),
                               ("server_id", Long(0)), ("bypass_document_validation", False), ("let", {})):
                self.record("get_" + key, "settings", value=value)
        if not local:
            self.record("set_server_id", "settings")
            self.record("get_server_id", "settings", value=descriptions.IDENTITY)

    def record(self, method, rule, args=None, *, absent=(), **out):
        req = {"api": CREATE if method == CREATE else PREFIX + method, **deepcopy(args or {})}
        self.calls.append(Call(("client.collection_" + rule,), None, req,
                               Contains({"events": [], **out}, ("error", *absent))))

    def configure(self, *, comment=None, variables=None, bypass=False):
        require(self.complete and not self.executed and not self.operations, "options precede all models")
        self.comment, self.let, self.bypass = deepcopy(comment), deepcopy(variables or {}), bypass
        for name, value in (("comment", comment), ("let", variables), ("bypass_document_validation", bypass)):
            if value is None:
                continue
            self.record("set_" + name, "settings", {"value": value})
            self.record("get_" + name, "settings", value=value)

    def append(self, method, match=None, doc=None, opts=None, *, upsert=False):
        require(self.complete and not self.executed and method in METHODS, "open collection bulk")
        kind = METHODS[method]
        simple = opts is None
        invalid_rule = "invalid"
        options = deepcopy(opts or {})
        require(type(match) is dict if kind != "insert" else match is None, "filter for update or delete")
        pipeline = type(doc) is list and method in ("update_one", "update_many")
        require(type(doc) is dict or pipeline if kind != "delete" else doc is None, "insert or change document")
        require(not upsert or kind == "update" and simple, "boolean upsert for plain updates only")
        api = method.removesuffix("_many") if simple else method + "_with_opts"
        args = {}
        if doc is not None:
            args["document"] = doc
        if match is not None:
            args["selector"] = match
        if not simple:
            args["opts"] = deepcopy(options)
        elif kind == "update":
            args["upsert"] = upsert
        if kind == "insert":
            require(not options, "no custom insert fields")
            op, valid = doc, True
        elif kind == "delete":
            limit = int(method == "remove_one")
            valid = options.pop("limit", limit) == limit
            op = {"q": match, "limit": limit, **options}
        else:
            multi = method == "update_many"
            valid = options.pop("multi", multi) is multi
            if not simple and type(doc) is dict:
                modifier = bool(doc) and next(iter(doc)).startswith("$")
                if modifier == (method == "replace_one"):
                    valid = False
                    invalid_rule = "bad_form"
            op = {"q": match, "u": doc, "upsert": options.pop("upsert", upsert), "multi": multi, **options}
        if valid:
            self.operations.append((kind, deepcopy(op)))
            self.record(api, "append", args, absent=CLEAN, **({} if simple else {"queued": True}))
        else:
            self.record(api, invalid_rule, args, queued=False, **INVALID)

    def dispatch(self, *, first=None, trace=None):
        groups = groupby(self.operations, key=lambda item: item[0])
        events, errors, upserts = [], [], []
        totals = {"nInserted": 0, "nMatched": 0, "nModified": 0, "nRemoved": 0, "nUpserted": 0}
        offset = 0
        for kind, group in groups:
            ops = [op for _, op in group]
            write = {kind: self.collection, ARRAYS[kind]: ops}
            if kind == "insert":
                write["ordered"] = self.ordered
            elif self.let:
                write["let"] = self.let
            cmd = {**write, "ordered": self.ordered, "writeConcern": {"w": 1}}
            if self.comment is not None:
                cmd["comment"] = self.comment
            if self.bypass:
                cmd["bypassDocumentValidation"] = True
            if self.active:
                cmd["lsid"] = {"id": self.active}
            excluded = ("txnNumber", "comment", "let", "bypassDocumentValidation")
            events.append(event(cmd, tuple(key for key in excluded if key not in cmd)))
            # Hints here are restricted to the always present primary index.
            # Keep the original statements in command monitoring.
            if kind != "insert":
                effect = deepcopy(write)
                for stmt in effect[ARRAYS[kind]]:
                    if "hint" in stmt:
                        require(stmt.pop("hint") in ("_id_", {"_id": 1}), "primary index hint")
                    if first is not None:
                        require(len(self.operations) == 1 and kind == "update" and not stmt["multi"]
                                and "sort" not in stmt and stmt["q"] == {} and first in self.data,
                                "choose one candidate of the unsorted empty-filter update")
                        stmt["q"] = {"_id": first}
            else:
                effect = write
            result = APPLY[kind](self.data, effect, set()).fields
            n = result["n"].value
            if kind == "update":
                count = len(result.get("upserted", []))
                totals["nMatched"] += n - count
                totals["nUpserted"] += count
                totals["nModified"] += result["nModified"].value
            else:
                totals["nInserted" if kind == "insert" else "nRemoved"] += n
            for key, target in (("upserted", upserts), ("writeErrors", errors)):
                for item in result.get(key, []):
                    index = item.fields["index"].value
                    target.append(Contains({**item.fields, "index": index + offset}))
            offset += len(ops)
            if trace is not None:
                # Record only abstract transitions. A failed ordered group can
                # expose the cumulative result and state of its preceding groups.
                trace.append((deepcopy(result), dict(totals), deepcopy(upserts), deepcopy(self.data)))
            if self.ordered and errors:
                break
        reply = {**totals, "writeErrors": errors}
        if upserts:
            reply["upserted"] = upserts
        failed = bool(errors)
        fields = {"events": events, "server": Long(0) if failed else descriptions.IDENTITY,
                  "reply": Contains(reply, ("writeConcernErrors",) + (() if upserts else ("upserted",)))}
        absent = ("error",)
        if failed:
            fields.update(code=errors[0].fields["code"].value, message=Kind.NONEMPTY)
        else:
            absent += ("code", "message")
        rules = ("client.collection_groups", "client.collection_offsets", "client.collection_stop", "client.monitor")
        if self.active:
            rules += ("client.explicit",)
        self.calls.append(Call(rules, events[0]["name"], {"api": PREFIX + "execute"}, Contains(fields, absent)))
        self.record("get_server_id", "settings", value=descriptions.IDENTITY)

    def submit(self, *, first=None, trace=None):
        require(not self.executed and self.local == (not self.operations), "one execution in its proper profile")
        self.executed = True
        profile = "replica" if self.active else "standalone"
        if self.local:
            self.record("execute", "empty", server=Long(0), reply={}, **INVALID)
        else:
            self.dispatch(first=first, trace=trace)
        self.record("destroy", "batch")
        if self.active:
            self.end()
        if not self.local:
            self.calls.extend(bulk_client.readback({"contract." + self.collection: self.data}))
        return ClientHistory("driver-" + self.name, tuple(self.calls), profile)


def invalid(c):
    for method in ("update_one", "update_many", "replace_one"):
        doc = {"v": 1} if method == "replace_one" else {"$set": {"v": 1}}
        c.append(method, {}, doc, {"multi": method != "update_many"})
    for method in ("remove_one", "remove_many"):
        c.append(method, {}, opts={"limit": int(method == "remove_many")})


def local():
    for key in ("client", "database", "collection"):
        yield CollectionBulk("no_" + key, direct=True, local=True, omit=key).submit()
    b = CollectionBulk("empty", local=True)
    b.configure(comment="unused", variables={"n": 4}, bypass=True)
    invalid(b)
    yield b.submit()


def mixed():
    b = CollectionBulk("mixed", direct=True, session=True)
    b.configure(comment={"source": "builder"}, variables={"id": 1})
    invalid(b)
    for i in range(1, 8):
        b.append("insert", doc={"_id": i, "v": i}, opts={} if i % 2 else None)
    b.append("update_one", {"$expr": {"$eq": ["$_id", "$$id"]}}, {"$inc": {"v": 1}})
    b.append("update_many", {"_id": {"$gt": 3}}, {"$set": {"many": True}})
    b.append("replace_one", {"_id": 2}, {"v": 10})
    b.append("replace_one", {"_id": 8}, {"v": 80}, {"upsert": True})
    b.append("update_one", {"_id": 3}, {"$set": {"v": 30}}, {"multi": False})
    b.append("update_many", {"_id": {"$lte": 2}}, {"$inc": {"v": 1}}, {"multi": True})
    b.append("remove_one", {"_id": 4})
    b.append("remove_many", {"_id": {"$gte": 7}})
    b.append("remove_one", {"_id": 5}, opts={"limit": 1})
    b.append("remove_many", {"_id": 6}, opts={"limit": 0})
    return b.submit()


def grouped(ordered):
    b = CollectionBulk("ordered" if ordered else "unordered", ordered=ordered)
    b.configure(comment="grouping", variables={"v": 8}, bypass=ordered)
    seed = Client(b.name)
    seed.insert([{"_id": 9}])
    b.data = seed.data
    b.calls.extend(seed.calls)
    b.append("insert", doc={"_id": 1})
    b.append("insert", doc={"_id": 2}, opts={})
    b.append("update_one", {"_id": 3}, {"$set": {"v": 1}}, upsert=True)
    b.append("insert", doc={"_id": 4})
    b.append("insert", doc={"_id": 9})
    b.append("insert", doc={"_id": 5})
    b.append("update_one", {"_id": 6}, {"$set": {"v": 2}}, upsert=True)
    b.append("insert", doc={"_id": 9})
    b.append("remove_one", {"_id": 9})
    return b.submit()


def histories():
    yield from local()
    yield from stable_client.ordinary([mixed(), grouped(True), grouped(False)])

ACTIONS = {"insertOne": "insert", "replaceOne": "replace_one", "updateOne": "update_one",
           "updateMany": "update_many", "deleteOne": "remove_one", "deleteMany": "remove_many"}
CHOICE = "collection_first"


def programs(vector):
    """Produce all allowed branches from published inputs, without any expected output."""
    require(set(vector) == {"suite", "testIndex", "documents", "arguments"}, "input vector only")
    args = vector["arguments"]
    require(set(args) <= {"comment", "let", "requests", "ordered"} and args.get("ordered", True) is True,
            "small ordered example")
    b = CollectionBulk("published_" + vector["suite"] + "_" + str(vector["testIndex"]))
    seed = Client(b.name)
    if vector["documents"]:
        seed.insert(vector["documents"], many=True)
    b.data = seed.data
    b.calls.extend(seed.calls)
    if "comment" in args or "let" in args:
        b.configure(comment=args.get("comment"), variables=args.get("let"))
    for request in args["requests"]:
        [(name, model)] = request.items()
        opts = dict(model)
        selector = opts.pop("filter", None)
        key = {"insertOne": "document", "replaceOne": "replacement"}.get(name, "update")
        doc = opts.pop(key, None)
        require(set(opts) <= {"hint", "arrayFilters", "sort", "upsert"}, "unexpected per-operation field")
        if "upsert" in opts:
            require(name == "replaceOne" and opts["upsert"] is True, "reviewed upsert option")
        b.append(ACTIONS[name], selector, doc, opts)
    if vector["suite"] == "bulkWrite-arrayFilters" and vector["testIndex"] == 0:
        require(len(b.data) == 2, "two possible first matches")
        return [deepcopy(b).submit(first=key) for key in sorted(b.data)]
    if vector["suite"] in ("bulkWrite-replaceOne-sort", "bulkWrite-updateOne-sort"):
        require(len(b.operations) == 1 and "sort" in b.operations[0][1], "one sorted statement")
        trace = []
        plan = b.submit(trace=trace)
        (result, _, _, _), = trace
        require("writeErrors" not in result, "successful sorted write")
        summary = {key: result[key] for key in ("ok", "n", "nModified")}
        steps = tuple(with_write_reply(call, summary) if call.request["api"] == PREFIX + "execute"
                      else call for call in plan.steps)
        return [replace(plan, steps=steps)]
    return [b.submit()]


def published(vector):
    plans = programs(vector)
    steps = []
    for group in zip(*(plan.steps for plan in plans), strict=True):
        call = group[0]
        if call.request["api"] == PREFIX + "execute":
            call = replace(call, rules=(*call.rules, "client.collection_examples"))
        if len(plans) > 1 and call.command in ("update", "find"):
            field = "reply" if call.command == "update" else "rows"
            choices = tuple(step.expect.fields[field] for step in group)
            require(choices[0] != choices[1], "distinct write outcomes")
            for other in group[1:]:
                fields = {**other.expect.fields, field: choices[0]}
                require(replace(other, expect=replace(other.expect, fields=fields)) == group[0],
                        "branch-independent inputs and events")
            values = {**call.expect.fields, field: OneOf(choices, agreement=CHOICE)}
            call = replace(call, rules=(*call.rules, "client.collection_choice"),
                           expect=replace(call.expect, fields=values))
            # Only this published case chooses between two documents.
            # Audit the branch for the first identifier independently
            # of the general requirement for consistent reply and rows.
            path = "/operations/0/expectResult" if field == "reply" else "/outcome/0"
            call = PublishedCall.alongside(call, "crud/unified/" + vector["suite"],
                                           f"/tests/{vector['testIndex']}" + path, EXAMPLE, **{field: choices[0]})
        else:
            require(all(step == group[0] for step in group), "only write summary and rows can vary")
        steps.append(call)
    return replace(plans[0], steps=tuple(steps))
