"""C collection bulks translate to contiguous groups of ordinary writes."""

from copy import deepcopy
from itertools import groupby

from . import bulk_client, descriptions, stable_client, writes
from .client import Call, Client, ClientHistory, event
from .session_client import SessionClient
from .terms import Contains, Kind, Long, require


PREFIX = "mongoc_bulk_operation_"
CREATE = "mongoc_collection_create_bulk_operation_with_opts"
INVALID = {"invalidArgument": True, "message": Kind.NONEMPTY}
CLEAN = ("invalidArgument", "message")
METHODS = {
    "insert": "insert", "replace_one": "update", "update_one": "update",
    "update_many": "update", "remove_one": "delete", "remove_many": "delete",
}
ARRAYS = {"insert": "documents", "update": "updates", "delete": "deletes"}
APPLY = {"insert": writes.insert, "update": writes.update, "delete": writes.delete}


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

    def configure(self, *, comment, variables, bypass=False):
        require(self.complete and not self.executed and not self.operations, "options precede all models")
        self.comment, self.let, self.bypass = deepcopy(comment), deepcopy(variables), bypass
        for name, value in (("comment", comment), ("let", variables), ("bypass_document_validation", bypass)):
            self.record("set_" + name, "settings", {"value": value})
            self.record("get_" + name, "settings", value=value)

    def append(self, method, match=None, doc=None, opts=None, *, upsert=False):
        require(self.complete and not self.executed and method in METHODS, "open collection bulk")
        kind = METHODS[method]
        simple = opts is None
        options = deepcopy(opts or {})
        require(type(match) is dict if kind != "insert" else match is None, "filter for update or delete")
        require(type(doc) is dict if kind != "delete" else doc is None, "insert or change document")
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
            op = {"q": match, "u": doc, "upsert": options.pop("upsert", upsert), "multi": multi, **options}
        if valid:
            self.operations.append((kind, deepcopy(op)))
            self.record(api, "append", args, absent=CLEAN, **({} if simple else {"queued": True}))
        else:
            self.record(api, "invalid", args, queued=False, **INVALID)

    def dispatch(self):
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
            result = APPLY[kind](self.data, write, set()).fields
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

    def submit(self):
        require(not self.executed and self.local == (not self.operations), "one execution in its proper profile")
        self.executed = True
        profile = "replica" if self.active else "standalone"
        if self.local:
            self.record("execute", "empty", server=Long(0), reply={}, **INVALID)
        else:
            self.dispatch()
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
