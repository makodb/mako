"""libmongoc 2.6.1 obligations for calls on fresh standalone collections."""

from dataclasses import dataclass, replace

from .histories import seed
from .terms import Bag, Bind, CarryRows, Contains, IfPresent, Kind, Long, Number, Ref, Sample, SourceReview, require
from .terms import RecoveryResult
from . import aggregation, catalog, collation, expressions, geo_near, query, reads, writes


@dataclass(frozen=True)
class Call:
    rules: tuple[str, ...]
    command: str | None
    request: dict
    expect: Contains | RecoveryResult


@dataclass(frozen=True)
class ComparedCall(Call):
    """One public driver result with an independent, grounded source predicate."""
    review: SourceReview

    @classmethod
    def alongside(cls, call, rule, expect):
        require(type(call) is Call and rule not in call.rules and type(expect) is Contains,
                "one separate public result predicate")
        return cls(call.rules, call.command, call.request, call.expect, SourceReview(rule, expect))


@dataclass(frozen=True)
class PublishedCall(Call):
    """A literal example can select one of several legal API results."""
    suite: str
    path: str
    example_rule: str
    example: Contains

    @classmethod
    def alongside(cls, call, suite, path, rule, **fields):
        require(type(call) is Call and fields and rule not in call.rules, "one specific published result")
        return cls((*call.rules, rule), call.command, call.request, call.expect,
                   suite + ".json", path, rule, Contains(fields))


@dataclass(frozen=True)
class ClientHistory:
    name: str
    steps: tuple[Call, ...]
    profile: str = "standalone"
    retry_writes: bool = False
    retry_reads: bool = False


def with_write_reply(step, summary):
    """Require a separate command success callback for one sorted write."""
    fields = step.expect.fields
    require(step.command in ("update", "bulkWrite") and len(fields["events"]) == 1,
            "one sorted write command")
    observation = [{"name": step.command, "reply": Contains(summary)}]
    return replace(step, rules=(*step.rules, "client.sorted_reply"),
                   request={**step.request, "observeWriteResult": True},
                   expect=replace(step.expect, fields={**fields, "succeeded": observation}))


def simple_commands(name, rule, steps):
    """Successful standalone calls without sessions or sensitive commands."""
    calls = []
    for step in steps:
        cmd = dict(step.request)
        db = cmd.pop("$db")
        require(not step.sequence and not step.flags and not step.review and not step.pending
                and not step.reopen_before and step.command not in ("createUser", "updateUser"),
                "ordinary standalone command")
        request = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
        absent = tuple(k for k in ("readConcern", "$readPreference", "writeConcern") if k not in cmd)
        started = {"name": step.command, "database": db, "command": Contains(cmd, absent)}
        result = Contains({"events": [started], "success": True, "reply": step.expect}, ("error",))
        calls.append(Call(("client.monitor", rule), step.command, request, result))
    return ClientHistory("driver-" + name, tuple(calls))


def event(command, absent=()):
    return {"name": next(iter(command)), "database": "contract", "command": Contains(command, absent)}


def statement_options(cmd, args, rules, hint, let):
    """Partition libmongoc options before executing a logical write."""
    extra = {}
    if hint is not None:
        require(hint == "_id_" or type(hint) is dict and hint == {"_id": 1}
                and type(hint["_id"]) is int, "primary index hint")
        extra["hint"] = args.setdefault("opts", {})["hint"] = hint
        rules.append("client.write_hint")
    if let is not None:
        require(type(let) is dict and let, "nonempty command variables")
        cmd["let"] = args.setdefault("opts", {})["let"] = let
        rules.append("client.write_let")
    return extra


class Client:
    """Derive C results and command-started events from abstract operations."""

    def __init__(self, name):
        self.name = name
        self.collection = "c_" + name
        self.calls = []
        self.data = {}
        self.catalog = catalog.Catalog()

    def finish(self):
        return ClientHistory("driver-" + self.name, tuple(self.calls))

    def call(self, api, args, rules, commands, *, success=True, absent=(), local_command=None, **result):
        request = {"api": "mongoc_collection_" + api, "collection": self.collection, **args}
        events = [event(cmd, absent if i == 0 else ()) for i, cmd in enumerate(commands)]
        if events:
            rules = (*rules, "client.monitor")
        expect = Contains({"events": events, "success": success, **result},
                          ("error",) if success else ())
        self.calls.append(Call(rules, next(iter(commands[0])) if commands else local_command,
                               request, expect))

    def insert(self, docs, many=False, ordered=None):
        require(many or len(docs) == 1, "insert_one takes exactly one document")
        cmd = {"insert": self.collection, "documents": docs}
        args = {"documents": docs} if many else {"document": docs[0]}
        if ordered is not None:
            cmd["ordered"] = ordered
            args["opts"] = {"ordered": ordered}
        result = writes.insert(self.data, cmd, set(), self.catalog.constraint(self.data, set(), False)).fields
        reply = {"insertedCount": result["n"].value}
        rules = ("client.batch" if many else "client.insert",)
        errors = result.get("writeErrors")
        options = {}
        if errors:
            code = errors[0].fields["code"].value
            require(code in (11000, 16746), "duplicate key or ambiguous index path")
            rules += ("client.write_error" if code == 11000 else "client.insert_ambiguous",)
            reply["writeErrors"] = errors
            options["error"] = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
        elif not many:
            reply["insertedId"] = docs[0]["_id"]
        if many:
            cmd.setdefault("ordered", True)
        self.call("insert_many" if many else "insert_one", args, rules, [cmd],
                  reply=Contains(reply, ("insertedId",) if errors else ()),
                  success=not errors, **options)

    def update(self, selector, update, *, many=False, upsert=False, sort=None, replace=False, let=None,
               compare=None, hint=None, array_filters=None):
        op = {"q": selector, "u": update}
        args = {"filter": selector, "update": update}
        rules = ["client.update"]
        if many:
            op["multi"] = True
        if upsert:
            op["upsert"] = True
            args["opts"] = {"upsert": True}
        if sort is not None:
            op["sort"] = sort
            args.setdefault("opts", {})["sort"] = sort
            rules.append("client.sort")
        if compare is not None:
            op["collation"] = args.setdefault("opts", {})["collation"] = compare
            rules.append("client.collated_write")
        if array_filters is not None:
            require(not replace and type(update) is dict and type(array_filters) is list and array_filters,
                    "nonempty array filters on a modifier update")
            op["arrayFilters"] = args.setdefault("opts", {})["arrayFilters"] = array_filters
            rules.append("client.array_filters")
        if replace:
            rules.append("client.replace")
        cmd = {"update": self.collection, "updates": [op]}
        if type(update) is list:
            rules.append("client.update_pipeline")
        extra = statement_options(cmd, args, rules, hint, let)
        result = writes.update(self.data, cmd, set()).fields
        errors = result.get("writeErrors")
        options = {}
        if errors:
            require(not many and array_filters and len(errors) == 1 and errors[0].fields["code"] == Number(40, True),
                    "one overlapping positional update")
            options["error"] = Contains({"domain": "server", "code": 40, "message": Kind.NONEMPTY})
            rules.append("client.filter_conflict")
        inserted = result.get("upserted", [])
        reply = {"matchedCount": result["n"].value - len(inserted),
                 "modifiedCount": result["nModified"].value, "upsertedCount": len(inserted)}
        if inserted:
            reply["upsertedId"] = inserted[0].fields["_id"]
        if errors:
            reply["writeErrors"] = errors
        sent = {"multi": IfPresent(False), "upsert": IfPresent(False), **op, **extra}
        cmd["updates"] = [Contains(sent, ("let",))]
        api = "replace_one" if replace else "update_many" if many else "update_one"
        self.call(api, args, tuple(rules), [cmd], absent=("collation", "hint", "arrayFilters"),
                  reply=Contains(reply, () if inserted else ("upsertedId",)), success=not errors, **options)

    def delete(self, selector, many=False, *, compare=None, hint=None, let=None):
        op = {"q": selector, "limit": 0 if many else 1}
        args = {"filter": selector}
        rules = ["client.delete"]
        if compare is not None:
            op["collation"] = compare
            args["opts"] = {"collation": compare}
            rules.append("client.collated_write")
        cmd = {"delete": self.collection, "deletes": [op]}
        extra = statement_options(cmd, args, rules, hint, let)
        result = writes.delete(self.data, cmd, set()).fields
        cmd["deletes"] = [Contains({**op, **extra}, ("let",))]
        self.call("delete_many" if many else "delete_one", args, tuple(rules), [cmd],
                  absent=("collation", "hint"), reply=Contains({"deletedCount": result["n"].value}))

    def find(self, selector, **opts):
        if "sort" not in opts and "batchSize" in opts and not geo_near.applies(selector):
            require(set(opts) == {"batchSize"}, "unordered full reads only")
            match = query.predicate(selector, set(), expression=expressions.selector(set(), "read.expression"))
            rows = [row for row in self.data.values() if match(row)]
            result = Bag(rows)
        else:
            rows = reads.select(list(self.data.values()), {"find": self.collection, "filter": selector, **opts},
                                set(), self.catalog.indexes, default=self.catalog.default_collation)
            require(rows is not None, "successful driver selection")
            result = rows
        cmds = [{"find": self.collection, "filter": selector, **opts}]
        rules = ("client.find",)
        if "projection" in opts:
            rules += ("client.projection",)
        if "collation" in opts:
            rules += ("client.collated_read",)
        if set(opts).intersection(("allowDiskUse", "let", "min", "max", "hint", "returnKey")):
            rules += ("client.find_options",)
        if size := opts.get("batchSize"):
            cmds[0]["batchSize"] = Number(size, True)
            for _ in range(size, len(rows), size):
                cmds.append({"getMore": Kind.LIVE_CURSOR, "collection": self.collection,
                             "batchSize": Long(size)})
            rules += ("client.more",)
        absent = () if "allowDiskUse" in opts else ("allowDiskUse",)
        if self.catalog.default_collation and "collation" not in opts:
            absent = (*absent, "collation")
        self.call("find_with_opts", {"filter": selector, "opts": opts}, rules, cmds, absent=absent, rows=result)

    def aggregate(self, stages, *, wrapped=False, sources=None, **opts):
        aggregation.options(opts)
        command = {"aggregate": self.collection, "pipeline": stages, "cursor": {},
                   **{k: v for k, v in opts.items() if k != "batchSize"}}
        args = {"pipeline": {"pipeline": stages} if wrapped else stages, "opts": opts}
        rules = ["client.aggregate", "client.agg_disk"]
        if stages and "$rankFusion" in stages[0]:
            rules.append("client.fusion")
        if "collation" in opts:
            rules.append("client.collated_read")
        if "let" in opts:
            rules.append("client.agg_let")
        if "comment" in opts:
            rules.append("client.comment")
        absent = ("batchSize",) + (() if "allowDiskUse" in opts else ("allowDiskUse",))
        if self.catalog.default_collation and "collation" not in opts:
            absent = (*absent, "collation")
            rules.append("client.collated_default")
        mode = collation.operation(opts, self.catalog.default_collation, set())
        rows = aggregation.pipeline(list(self.data.values()), stages, set(), opts.get("let"), mode,
                                    sources=sources, indexes=self.catalog.indexes)
        commands = [command]
        if size := opts.get("batchSize"):
            require(type(rows) is not CarryRows, "single default batch for unordered carry")
            if type(rows) is Sample:
                require(rows.count is not None, "fixed draw size for monitored batches")
                length = rows.count
                rules.append("client.sample_batches")
            else:
                length = len(rows.members) if type(rows) is Bag else len(rows)
            require(not length or length % size, "undetermined final getMore")
            command["cursor"]["batchSize"] = size
            rules.append("client.agg_batches")
            for _ in range(size, length, size):
                continuation = {"getMore": Kind.LIVE_CURSOR, "collection": self.collection,
                                "batchSize": Long(size)}
                if "comment" in opts:
                    continuation["comment"] = opts["comment"]
                commands.append(continuation)
        self.call("aggregate", args, tuple(rules), commands, absent=absent, rows=rows)

    def count(self, selector, **opts):
        mode = collation.operation(opts, None, set())
        match = collation.matcher(selector, set(), mode, expression=expressions.selector(set(), "stage.expression"))
        rows = [r for r in self.data.values() if match(r)]
        stages = [{"$match": selector}]
        if "skip" in opts:
            stages.append({"$skip": opts["skip"]})
            rows = rows[opts["skip"]:]
        if "limit" in opts:
            stages.append({"$limit": opts["limit"]})
            rows = rows[:opts["limit"]]
        stages.append({"$group": {"_id": 1, "n": {"$sum": 1}}})
        command = {"aggregate": self.collection, "pipeline": stages, "cursor": {}}
        rules = ["client.count"]
        if mode:
            command["collation"] = mode
            rules.append("client.collated_read")
        self.call("count_documents", {"filter": selector, "opts": opts}, tuple(rules),
                  [command], count=Long(len(rows)))


def example_call(c, name, args):
    """Translate the reviewed single-operation subset of the CRUD specification."""
    selector = args.get("filter", {})
    for option in ("hint", "let"):
        require(option not in args or args[option] is not None, "null option")
    if name in ("insertOne", "insertMany"):
        many = name == "insertMany"
        c.insert(args["documents"] if many else [args["document"]], many=many)
    elif name in ("updateOne", "updateMany", "replaceOne"):
        replacement = name == "replaceOne"
        query.fields(args, ["filter", "replacement" if replacement else "update"],
                     ["sort", "let", "hint", "comment"])
        c.update(selector, args["replacement" if replacement else "update"],
                 many=name == "updateMany", replace=replacement, sort=args.get("sort"),
                 let=args.get("let"), hint=args.get("hint"))
    elif name in ("deleteOne", "deleteMany"):
        query.fields(args, ["filter"], ["let", "hint", "comment"])
        c.delete(selector, many=name == "deleteMany", let=args.get("let"), hint=args.get("hint"))
    elif name == "aggregate":
        c.aggregate(args["pipeline"], **{k: v for k, v in args.items() if k != "pipeline"})
        return c.calls[-1]
    elif name == "countDocuments":
        c.count(selector)
    elif name == "find":
        opts = {key: args[key] for key in ("batchSize", "allowDiskUse", "let") if key in args}
        c.find(selector, **opts)
    else:
        raise ValueError(f"unmodeled example method {name}")
    if "comment" in args:
        step = c.calls.pop()
        request = dict(step.request)
        request["opts"] = {**request.get("opts", {}), "comment": args["comment"]}
        expected = dict(step.expect.fields)
        events = []
        for started in expected["events"]:
            payload = {**started["command"].fields, "comment": args["comment"]}
            events.append({**started, "command": Contains(payload, started["command"].absent)})
        expected["events"] = events
        rules = (*step.rules, "client.comment")
        if len(events) > 1:
            rules += ("client.more_comment",)
        c.calls.append(replace(step, rules=rules, request=request,
                               expect=Contains(expected, step.expect.absent)))
    return c.calls[-1]


def example_histories():
    c = Client("paged_comment")
    c.insert(seed(), many=True)
    example_call(c, "find", {"filter": {}, "batchSize": 2, "comment": {"operation": 7}})
    yield c.finish()

    for name in ("updateOne", "replaceOne"):
        c = Client("sorted_" + name)
        c.insert(seed(), many=True)
        change = {"update": {"$inc": {"v": 2}}} if name == "updateOne" else {"replacement": {"v": 2}}
        example_call(c, name, {"filter": {"_id": {"$gt": 2}}, "sort": {"_id": -1}, **change})
        c.find({}, sort={"_id": 1})
        yield c.finish()

    for i, comment in enumerate(("ticket", {"sequence": 1, "batch": True})):
        c = Client(f"comments_{i}")
        one = {"filter": {"_id": 7}}
        for name, args in (
            ("insertOne", {"document": {"_id": 7, "v": 0}}),
            ("insertMany", {"documents": [{"_id": 8}, {"_id": 9}]}),
            ("updateOne", {**one, "update": {"$inc": {"v": 1}}}),
            ("updateMany", {"filter": {}, "update": {"$set": {"flag": 2}}}),
            ("replaceOne", {**one, "replacement": {"v": 3}}),
            ("find", one),
            ("countDocuments", {"filter": {}}),
            ("deleteOne", one),
            ("deleteMany", {"filter": {"flag": 2}}),
        ):
            example_call(c, name, {**args, "comment": comment})
        c.find({})
        yield c.finish()


def histories():
    yield from example_histories()
    c = Client("aggregate")
    c.insert(seed(), many=True)
    c.aggregate([{"$sort": {"_id": 1}}], batchSize=2, comment={"operation": 5})
    c.aggregate([{"$group": {"_id": "$group", "total": {"$sum": "$v"}}}],
                wrapped=True, allowDiskUse=False)
    c.aggregate([{"$match": {"v": {"$gt": 5}}}, {"$count": "total"}],
                allowDiskUse=True, hint="_id_")
    yield c.finish()

    c = Client("aggregate_vars")
    c.insert([{"_id": 3}])
    c.aggregate([{"$match": {"$expr": {"$eq": ["$_id", "$$selector"]}}},
                 {"$project": {"_id": 0, "label": "$$label", "value": "$$sample"}}],
                let={"selector": 3, "label": {"$literal": "$label"}, "sample": {"$rand": {}}})
    yield c.finish()
    c = Client("identity")
    doc = {"tag": "generated"}
    sent = {"_id": Bind("created", Kind.OBJECT_ID), **doc}
    c.call("insert_one", {"document": doc}, ("client.oid",),
           [{"insert": c.collection, "documents": [sent]}],
           reply=Contains({"insertedCount": 1, "insertedId": Ref("created")}))
    c.call("find_with_opts", {"filter": doc}, ("client.find", "client.oid"),
           [{"find": c.collection, "filter": doc}], rows=[{"_id": Ref("created"), **doc}])
    yield c.finish()

    c = Client("changes")
    c.insert([{"_id": 1, "v": 3}])
    c.insert([{"_id": 1, "v": 4}])
    c.update({"_id": 1}, {"$set": {"v": 3}})
    c.update({"_id": 2}, {"$set": {"v": 3}}, upsert=True)
    c.update({"v": 3}, {"$inc": {"v": 1}}, many=True)
    c.find({}, sort={"_id": -1})
    c.delete({"_id": 1})
    c.delete({"v": 4}, many=True)
    c.find({})
    yield c.finish()

    c = Client("pipeline")
    c.insert(seed(), many=True)
    c.update({"$expr": {"$eq": ["$_id", "$$key"]}}, [{"$set": {"seen": "$$label"}}],
             let={"key": 1, "label": "selected"})
    c.update({"$expr": {"$eq": ["$group", "$$g"]}}, [{"$set": {"v": "$$target"}}],
             many=True, let={"g": 1, "target": 8})
    c.find({}, sort={"_id": 1})
    yield c.finish()

    c = Client("batch")
    c.insert(seed(), many=True)
    c.find({}, sort={"_id": 1}, batchSize=2, projection={"v": 1})
    c.count({"group": 1}, skip=1, limit=1)
    c.count({"_id": 99})
    c.insert([{"_id": 7}, {"_id": 2}, {"_id": 8}], many=True, ordered=False)
    c.find({}, sort={"_id": 1})
    yield c.finish()

    c = Client("invalid")
    c.insert([{"_id": 1, "preserved": True}])
    for api, change in (("update_one", {"plain": 1}), ("replace_one", {"$set": {"x": 1}})):
        c.call(api, {"filter": {"_id": 1}, "update": change}, ("client.invalid",), [],
               success=False, local_command="update",
               error=Contains({"domain": "command", "invalidArgument": True,
                                              "message": Kind.NONEMPTY}))
    c.find({"_id": 1})
    yield c.finish()
