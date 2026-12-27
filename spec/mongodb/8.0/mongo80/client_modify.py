"""Local snapshot semantics and submissions with reusable findAndModify options."""

from copy import deepcopy
from dataclasses import replace

from .atomic_client import AtomicClient
from .client_settings import Settings, local
from .stable_client import annotate
from .terms import Contains, Long, require


REMOVE, UPSERT, NEW = 1, 2, 4
BYPASS = "bypass_document_validation"
LIMIT = "max_time_ms"
DOCUMENTS = ("sort", "update", "fields")
OPTIONAL = (*DOCUMENTS, "new", "remove", "upsert", "maxTimeMS", "bypassDocumentValidation",
            "comment", "let", "hint", "collation")


class Builder:
    def __init__(self, calls, slot):
        self.calls = calls
        self.slot = slot
        self.live = True
        self.state = {"flags": 0, BYPASS: False, LIMIT: 0, "extra": {}}
        self.record("new", "owner")

    def record(self, action, rule, args=None, **result):
        require(self.live, "destroyed options")
        self.calls.append(local("find_and_modify_opts_" + action, "modify_" + rule,
                                args, slot=self.slot, **result))

    def get(self, key):
        require(key in DOCUMENTS or key in self.state, "unknown option")
        rule = "doc" if key in DOCUMENTS else "extra" if key == "extra" else "value"
        value = self.state.get(key, {})
        self.record("get_" + key, rule, value=Long(value) if key == LIMIT else deepcopy(value))

    def set(self, key, value):
        if key in DOCUMENTS:
            require(value is None or type(value) is dict, "document or null")
            self.record("set_" + key, "doc", {"input": deepcopy(value)}, success=value is not None)
            if value is None:
                return
        else:
            require((key == BYPASS and type(value) is bool)
                    or (key == LIMIT and type(value) is int and 0 <= value < 2**32)
                    or (key == "flags" and type(value) is int and 0 <= value <= 7), "option range")
            self.record("set_" + key, "value", {"input": Long(value) if key == LIMIT else value})
        self.state[key] = deepcopy(value)

    def append(self, extra):
        require(extra is None or type(extra) is dict and self.state["extra"].keys().isdisjoint(extra),
                "distinct extra fields")
        self.record("append", "extra", {"input": deepcopy(extra)})
        if extra:
            self.state["extra"].update(deepcopy(extra))

    def inspect(self):
        for key in (*DOCUMENTS, "flags", BYPASS, LIMIT, "extra"):
            self.get(key)

    def destroy(self):
        self.record("destroy", "owner")
        self.live = False

    def submit(self, client, query):
        s = self.state
        require(self.live and self.calls is client.calls and s[LIMIT] < 2**31, "live builder and signed limit")
        require(set(s["extra"]) <= {"comment", "let", "hint", "collation"}, "modeled extras")
        options = {"filter": query, **s["extra"]}
        if "sort" in s:
            options["sort"] = s["sort"]
        if "fields" in s:
            options["projection"] = s["fields"]
        flags = s["flags"]
        if flags & REMOVE:
            require(flags == REMOVE and "update" not in s, "remove alone")
            method = "findOneAndDelete"
        else:
            require("update" in s, "update required")
            method = "findOneAndUpdate"
            options["update"] = s["update"]
            options["returnDocument"] = "After" if flags & NEW else "Before"
            options["upsert"] = bool(flags & UPSERT)
        call = client.modify(method, options, bypass=s[BYPASS])
        event, = call.expect.fields["events"]
        command = dict(event["command"].fields)
        if s[BYPASS]:
            command["bypassDocumentValidation"] = True
        if s[LIMIT]:
            command["maxTimeMS"] = s[LIMIT]
        pattern = Contains(command, tuple(k for k in OPTIONAL if k not in command))
        expect = replace(call.expect, fields={**call.expect.fields,
                                              "events": [{**event, "command": pattern}]})
        request = {"api": call.request["api"], "collection": client.collection,
                   "modifySlot": self.slot, "filter": query}
        self.calls[-1] = replace(call, rules=(*call.rules, "client.modify_submit"),
                                 request=request, expect=expect)


def snapshots():
    calls = []
    first = Builder(calls, 0)
    first.inspect()
    second = Builder(calls, 1)
    for field, a, b in (("sort", {"x": 1}, {"_id": -1}),
                        ("fields", {"_id": 0, "x": 1}, {"nested.x": 1}),
                        ("update", {"$inc": {"x": 1}}, {"$set": {"x": {"v": "z" * 160}}})):
        for value in (None, a, None, b, {}):
            first.set(field, value)
            first.get(field)
            first.get(field)
        second.set(field, a)
    for key, values in (("flags", (REMOVE, UPSERT | NEW, NEW, 0)),
                        (BYPASS, (True, False)), (LIMIT, (1, 2**31, 2**32 - 1, 0))):
        for value in values:
            first.set(key, value)
            first.get(key)
        second.set(key, values[0])
    for extra in (None, {}, {"comment": {"label": "q" * 150}}, {"let": {"x": 1}}, None):
        first.append(extra)
        first.get("extra")
    second.append({"hint": "_id_"})
    first.inspect()
    first.destroy()
    second.inspect()
    second.destroy()
    return Settings("driver-modify-local", tuple(calls))


def submissions():
    c = AtomicClient("builder")
    c.insert([{"_id": 1, "x": 3}, {"_id": 2, "x": 6}], many=True)
    a = Builder(c.calls, 0)
    a.set("update", {"$inc": {"x": 1}})
    a.submit(c, {"_id": 1})
    a.set("sort", {"_id": -1})
    a.set("fields", {"x": 1, "_id": 0})
    a.set("flags", NEW)
    a.set(LIMIT, 60000)
    a.append({"comment": "retained"})
    a.submit(c, {})
    a.set("update", {"$set": {"x": 9}})
    a.set("flags", NEW | UPSERT)
    a.set(LIMIT, 0)
    a.append({"hint": "_id_"})
    a.submit(c, {"_id": 3})
    c.setup({"collMod": c.collection, "validator": {"x": {"$type": "int"}}})
    a.set("update", {"$set": {"x": "unvalidated"}})
    a.set("update", None)
    a.set("flags", 0)
    a.set(BYPASS, True)
    a.submit(c, {"_id": 1})
    a.set(BYPASS, False)
    a.submit(c, {"_id": 2})
    a.inspect()
    b = Builder(c.calls, 1)
    b.set("flags", REMOVE)
    b.set("sort", {"_id": -1})
    b.submit(c, {})
    b.destroy()
    a.inspect()
    a.destroy()
    c.find({}, sort={"_id": 1})
    return Settings("driver-modify-command", tuple(annotate(call, None) for call in c.calls))


def histories():
    return [snapshots(), submissions()]
