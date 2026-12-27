"""One 8.0 client bulk with one-use builder and separately owned return values."""

from copy import deepcopy

from . import bulk_client, descriptions, stable_client
from .client import Call, Client, ClientHistory
from .session_client import SessionClient
from .terms import Contains, Kind, require


INVALID = {"invalidArgument": True, "message": Kind.NONEMPTY}
CLEAN = ("invalidArgument", "message")
PREFIX = "mongoc_bulkwrite"
ID = descriptions.IDENTITY


class Bulk(SessionClient):
    def __init__(self, name, *, attached=True, selected=False, session=False):
        super().__init__("handles_" + name)
        self.attached = attached
        self.selected = selected
        self.executed = False
        self.models = []
        self.settings = {}
        self.extra = {}
        if selected:
            self.calls.extend(descriptions.select_id(write=True))
        if session:
            require(selected, "select a member before opening the explicit session")
            self.start()
        self.record("client_bulkwrite_new" if attached else "_new", "handle", created=True)
        if session:
            require(attached, "assign a client before the session")
            self.record("_set_session", "setting")
        self.record("opts_new", "setting", created=True)
        self.identity(False)
        if selected:
            self.record("opts_set_serverid", "setting")

    def record(self, api, rule, args=None, *, absent=(), **expected):
        function = "mongoc_" + api if api.startswith("client_") else PREFIX + api
        request = {"api": function, "bulkHandle": True, **deepcopy(args or {})}
        self.calls.append(Call(("client.bulk_" + rule,), None, request,
                               Contains({"events": [], **expected}, ("error", *absent))))

    def identity(self, known):
        for fn, value in (("_check_acknowledged", True), ("_serverid", ID)):
            fields = {"value": value} if known else INVALID
            self.record(fn, "identity", ok=known, absent=CLEAN if known else ("value",), **fields)

    def attach(self):
        require(not self.executed and not self.attached, "attach one client before submitting")
        self.record("_set_client", "handle")
        self.attached = True

    def setting(self, key, value):
        require(not self.executed, "builder already consumed")
        if key == "extra":
            require(type(value) is dict and set(value) == {"comment"} and "comment" not in self.settings,
                    "only a nonconflicting extra comment")
            self.extra = deepcopy(value)
        else:
            require(key in ("ordered", "bypassDocumentValidation", "let", "comment", "verboseResults",
                            "writeConcern") and key not in self.extra, "unsupported or conflicting setter")
            self.settings[key] = deepcopy(value)
        self.record("opts_set_" + key.lower(), "setting", {"value": value})

    def append(self, method, ns, *, query=None, value=None, **opts):
        require(not self.executed, "builder already consumed")
        name = method.lower()
        args = {"namespace": ns, **deepcopy(opts)}
        inputs = {"namespace": ns}
        if query is not None:
            args["filter"] = inputs["filter"] = deepcopy(query)
        invalid = False
        if value is not None:
            inputs["value"] = deepcopy(value)
            key = {"insertOne": "document", "replaceOne": "replacement"}.get(method, "update")
            args[key] = inputs["value"]
            if key != "document" and type(value) is dict and value:
                invalid = (key == "update") != next(iter(value)).startswith("$")
        model = {method: args}
        if invalid:
            require(not opts and type(query) is dict and method in ("replaceOne", "updateOne", "updateMany"),
                    "invalid first field in a plain model")
        else:
            bulk_client.translate(model, {})
            self.models.append(model)
        prefix = "_" + name + "opts_"
        self.record(prefix + "new", "append", created=True)
        for key, option in opts.items():
            self.record(prefix + "set_" + key.lower(), "append", {"value": option})
        self.record("_append_" + name, "bad_model" if invalid else "append", inputs,
                    appended=not invalid, absent=() if invalid else CLEAN, **(INVALID if invalid else {}))
        self.record(prefix + "destroy", "append")

    def inspect_result(self, result):
        for name in ("inserted", "matched", "modified", "upserted", "deleted"):
            self.record("result_" + name + "count", "return", value=result[name + "Count"])
        for name in ("insert", "update", "delete"):
            self.record("result_" + name + "results", "return", value=result.get(name + "Results"))
        self.record("result_serverid", "identity", value=ID)
        self.record("result_destroy", "return")

    def inspect_exception(self, exc):
        failed = exc["topLevelError"]
        self.record("exception_error", "details", failed=failed, absent=() if failed else CLEAN,
                    **(INVALID if failed else {}))
        for key in ("writeErrors", "writeConcernErrors", "errorReply"):
            self.record("exception_" + key.lower(), "details", value=exc.get(key, {}))
        self.record("exception_destroy", "details")

    def submit(self, state=None):
        require(not self.executed, "only one execution per handle")
        self.executed = True
        session = self.active
        if self.models and self.attached:
            require(self.selected, "bind the selected server for a live call")
            args = {"models": self.models, **self.settings, **self.extra}
            step, after = bulk_client.execute(state or {}, args)
            fields = step.expect.fields
            result, exc = fields.get("result"), fields.get("exception")
            event, = fields["events"]
            rules = (*step.rules, "client.bulk_return")
            if session:
                cmd = event["command"]
                cmd = Contains({**cmd.fields, "lsid": {"id": session}}, (*cmd.absent, "txnNumber"))
                event = {**event, "command": cmd}
                rules += ("client.explicit",)
            self.calls.append(Call(rules, "bulkWrite", {"api": PREFIX + "_execute", "bulkHandle": True},
                                   Contains({"events": [event], "hasResult": result is not None,
                                             "hasException": exc is not None}, ("error",))))
            self.identity(True)
        else:
            require(not self.selected and state is None, "reject locally before discovery")
            self.record("_execute", "empty", hasResult=False, hasException=True)
            result, exc, after = None, {"topLevelError": True}, {}
            self.identity(False)

        # Result and exception may survive both the builder and the options.
        self.record("opts_destroy", "setting")
        self.record("_destroy", "handle")
        if session:
            self.end()
        if result is not None:
            self.inspect_result(result)
        if exc is not None:
            self.inspect_exception(exc)
        self.calls.extend(bulk_client.readback(after))
        return ClientHistory("driver-" + self.name, tuple(self.calls), "replica" if session else "standalone")


def local():
    invalid = Bulk("rejections")
    for name in ("updateOne", "updateMany"):
        invalid.append(name, "contract.local", query={}, value={"field": 4})
    invalid.append("replaceOne", "contract.local", query={}, value={"$set": {"x": 1}})

    missing = Bulk("detached", attached=False)
    missing.append("insertOne", "contract.local", value={"_id": 1})
    return invalid.submit(), missing.submit()


def mixed():
    b = Bulk("mixed", selected=True, session=True)
    ns = "contract." + b.collection
    b.setting("ordered", True)
    b.setting("bypassDocumentValidation", False)
    b.setting("verboseResults", False)
    b.setting("verboseResults", True)
    b.setting("writeConcern", {"w": "majority"})
    b.setting("let", {"key": 1})
    b.setting("comment", "obsolete")
    b.setting("comment", {"source": "handles"})
    for i in (2, 1, 3, 4):
        b.append("insertOne", ns, value={"_id": i, "list": [i, 2], "v": i})
    single = {"hint": "_id_", "collation": {"locale": "simple"}}
    many = {**single, "hint": {"_id": 1}}
    b.append("updateOne", ns, query={"$expr": {"$eq": ["$_id", "$$key"]}},
             value={"$set": {"selected": True}})
    b.append("updateOne", ns, query={"_id": 1},
             value={"$set": {"list.$[x]": 5}}, arrayFilters=[{"x": 1}], upsert=False,
             sort={"_id": 1}, **single)
    b.append("updateMany", ns, query={"_id": {"$gt": 1}},
             value={"$set": {"list.$[a]": 0}}, arrayFilters=[{"a": {"$lte": 2}}], upsert=False, **many)
    b.append("replaceOne", ns, query={}, value={"v": 8}, upsert=False, sort={"_id": -1}, **single)
    b.append("deleteOne", ns, query={"v": 8}, **single)
    b.append("deleteMany", ns, query={"v": {"$gte": 3}}, **many)
    return b.submit()


def errors():
    for name, ordered, verbose, keys in (("stopped", True, False, (1, 2)),
                                         ("partial", True, True, (2, 1, 3)),
                                         ("continued", False, False, (1, 2, 3))):
        b = Bulk(name, attached=False, selected=True)
        ns = "contract." + b.collection
        b.setting("ordered", ordered)
        b.setting("verboseResults", verbose)
        b.setting("extra", {"comment": "retained"})
        seed = Client(b.name)
        seed.insert([{"_id": 1}])
        b.calls.extend(seed.calls)
        b.append("updateOne", ns, query={}, value={"wrong": 1})
        for key in keys:
            b.append("insertOne", ns, value={"_id": key})
        b.attach()
        yield b.submit({ns: seed.data})


def invalid_after_prefix():
    """The C builder rejects the last replacement before any execution."""
    from dataclasses import replace

    from . import bulk_counts
    from .terms import Number, ok

    b = Bulk("invalid_suffix")
    coll = "bulk_invalid_suffix"
    ns = "contract." + coll
    b.calls.insert(0, bulk_counts.hello())
    b.append("insertOne", ns, value={"a": "b"})
    prefix = b.calls[-2]
    appended = replace(prefix.expect, fields={**prefix.expect.fields, "acceptedCount": bulk_counts.MAX})
    b.calls[-2] = replace(prefix, request={**prefix.request, "repeatAppend": bulk_counts.MAX},
                          rules=(*prefix.rules, "client.bulk_eager_append"), expect=appended)
    b.append("replaceOne", ns, query={}, value={"$a": "b"})
    b.record("opts_destroy", "setting")
    b.record("_destroy", "handle")
    read = bulk_counts.command("client.bulk_unsubmitted", "contract",
                               {"count": coll, "query": {"a": "b"}}, ok(n=Number(0, True)))
    return ClientHistory("driver-" + b.name, (*b.calls, read))


def histories():
    yield from local()
    yield from stable_client.ordinary([mixed(), *errors(), invalid_after_prefix()])
