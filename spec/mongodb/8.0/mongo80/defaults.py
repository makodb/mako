"""Global read and write defaults on a fresh single-voter deployment."""

from copy import deepcopy
from dataclasses import replace

from .client import Call, ClientHistory
from .histories import read_all
from .model import Model
from .query import fields
from .terms import Bind, Contains, IfPresent, Kind, Number, Ref, SourceReview, Step, fail, ok, require

WIRE = ("wire.frame", "wire.body")
MAJORITY = {"w": "majority"}


class Defaults:
    def __init__(self, name):
        self.model = Model("defaults_" + name, "items", "defaults_" + name, profile="replica")
        self.read = None
        self.write = None
        self.revision = 0
        self.observed = False

    def admin(self, rule, body, result, review=None):
        self.model.steps.append(Step((*WIRE, rule), {**deepcopy(body), "$db": "admin"}, result, review=review))

    def settings(self, *, getter):
        result = {}
        for field, value in (("defaultReadConcern", self.read), ("defaultWriteConcern", self.write)):
            source = "global" if value else "implicit"
            result[field + "Source"] = source if getter else IfPresent(source)
            if value:
                opts = dict(value)
                if field == "defaultWriteConcern":
                    opts["wtimeout"] = (Number(value["wtimeout"], True) if "wtimeout" in value
                                        else IfPresent(Number(0, True)))
                result[field] = Contains(opts)
        return result

    def get(self, cached=None, comment=None):
        body = {"getDefaultRWConcern": 1}
        if cached is not None:
            require(type(cached) is bool, "boolean inMemory")
            body["inMemory"] = cached
        if comment is not None:
            body["comment"] = comment
        result = self.settings(getter=True)
        implicit = {"defaultReadConcern": {"level": "local"}, "defaultWriteConcern": MAJORITY}
        absent = tuple(k for k in implicit if k not in result)
        review = SourceReview("defaults.omission", Contains({}, absent)) if absent else None
        for key in absent:
            result[key] = IfPresent(Contains(implicit[key]))
        if self.revision:
            for name, kind in (("updateOpTime", Kind.LOGICAL_TIME), ("updateWallClockTime", Kind.WALL_TIME)):
                label = name + str(self.revision)
                result[name] = Ref(label) if self.observed else Bind(label, kind)
            result["localUpdateWallClockTime"] = Kind.WALL_TIME
            self.observed = True
        reply = ok(**result)
        if not self.revision:
            reply = replace(reply, absent=(*reply.absent, "updateOpTime"))
        self.admin("defaults.get" if self.revision else "defaults.initial", body, reply, review)

    def set(self, *, read=None, write=None, majority=False, comment=None):
        body = {"setDefaultRWConcern": 1}
        invalid = read is None and write is None
        if read is not None:
            fields(read, [], ["level"])
            if read:
                require(type(read["level"]) is str, "read concern name")
                invalid |= read["level"] not in ("local", "majority", "available")
            body["defaultReadConcern"] = read
        if write is not None:
            fields(write, [], ["w", "wtimeout"])
            if write:
                w, timeout = write.get("w"), write.get("wtimeout", 0)
                require(w == "majority" or type(w) is int and w in (0, 1, 2), "named majority or small w")
                require(type(timeout) is int and timeout >= 0, "nonnegative timeout")
                invalid |= w == 0
            else:
                require(self.write is not None, "unset a previously configured value")
                invalid = True
            body["defaultWriteConcern"] = write
        if majority:
            body["writeConcern"] = MAJORITY
        if comment is not None:
            body["comment"] = comment
        if invalid:
            self.admin("defaults.fixed" if write == {} else "defaults.invalid", body, fail())
            return
        if read is not None:
            self.read = deepcopy(read) or None
        if write is not None:
            self.write = deepcopy(write)
        self.revision += 1
        self.observed = False
        result = self.settings(getter=False)
        if read == {}:
            result["defaultReadConcern"] = Contains({"level": "local"})
            result["defaultReadConcernSource"] = "implicit"
        self.admin("defaults.reset" if read == {} else "defaults.set", body, ok(**result))

    def insert(self, ident, explicit=None):
        require(self.write is not None and (explicit is None or type(explicit) is int and explicit in (1, 2)),
                "write concern selection")
        concern = self.write if explicit is None else {"w": explicit, "wtimeout": 500}
        require(concern["w"] != 2 or concern.get("wtimeout", 0) > 0, "bounded acknowledgment wait")
        require(ident not in self.model.state.data, "insert must take effect")
        body = {"insert": self.model.collection, "documents": [{"_id": ident}]}
        self.model.issue(body)
        step = self.model.steps.pop()
        if explicit is not None:
            step = replace(step, request={**step.request, "writeConcern": concern})
        if concern["w"] == 2:
            source = "customDefault" if explicit is None else "clientSupplied"
            info = Contains({"w": Number(2, True), "wtimeout": Number(concern["wtimeout"], True),
                             "provenance": IfPresent(source)})
            error = Contains({"code": Number(100, True), "errmsg": Kind.NONEMPTY,
                              "errInfo": Contains({"writeConcern": info})})
            result = Contains({**step.expect.fields, "writeConcernError": error}, ("writeErrors",))
            step = replace(step, expect=result)
        self.model.steps.append(replace(step, rules=(*step.rules, "defaults.apply")))


def configured(name):
    d = Defaults(name)
    d.set(read={"level": "majority"}, write={"w": 1, "wtimeout": 500}, majority=True,
          comment={"intent": "defaults"})
    d.get(False)
    d.get(True)
    return d


def histories():
    d = Defaults("initial")
    for cached in (None, False, True):
        d.get(cached, "inspect")
    yield d.model.finish()

    d = configured("changes")
    for level in ("available", "local", "majority"):
        d.set(read={"level": level})
        d.get(True)
        d.get(False, ["disk", level])
    d.set(write=MAJORITY, majority=True)
    d.get()
    d.get(True)
    d.set(read={})
    d.get()
    yield d.model.finish()

    d = configured("invalid")
    for options in ({}, {"read": {"level": "snapshot"}}, {"read": {"level": "linearizable"}},
                    {"read": {"level": "available"}, "write": {"w": 0}}, {"write": {}}):
        d.set(**options)
        d.get()
        d.get(True)
    yield d.model.finish()

    d = Defaults("operation")
    d.set(write={"w": 2, "wtimeout": 500}, majority=True)
    d.get()
    d.insert(1)
    d.insert(2, explicit=1)
    read_all(d.model)
    d.set(write=MAJORITY, majority=True)
    d.insert(3)
    d.insert(4, explicit=2)
    read_all(d.model)
    yield d.model.finish()


def clients():
    d = configured("client")
    d.set(read={"level": "local"})
    d.get(comment="after")
    calls = []
    for s in d.model.steps:
        cmd = dict(s.request)
        db = cmd.pop("$db")
        request = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
        absent = tuple(f for f in ("readConcern", "writeConcern") if f not in cmd)
        direct = {**cmd, "$readPreference": {"mode": "primaryPreferred"}}
        event = {"name": s.command, "database": db, "command": Contains(direct, absent)}
        result = Contains({"events": [event], "success": True, "reply": s.expect}, ("error",))
        calls.append(Call(("client.monitor", "client.defaults"), s.command, request, result))
    yield ClientHistory("driver-defaults", tuple(calls), "replica")
