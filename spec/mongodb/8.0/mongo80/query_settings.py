"""One configured command shape at a time on a private one-voter replica."""

from copy import deepcopy
from dataclasses import replace

from .catalog_options import base, definition
from .explain import explain
from .replica import bootstrap, simple_admin
from .terms import Bind, Contains, History, IfPresent, Kind, Long, NamespaceIn, OneOf, Ref, Step, fail, ok, require

WIRE = ("wire.frame", "wire.body")
IDENTITY = Ref("shape_id", Kind.HEX)


class Settings:
    def __init__(self, name, command="find"):
        require(command in ("find", "aggregate", "distinct"), "command with a query shape")
        self.m = base("shape_" + name, profile="replica")
        self.command = command
        self.current = None
        self.namespace = {"db": self.m.database, "coll": self.m.collection}
        self.m.issue({"createIndexes": self.m.collection, "indexes": [definition("x")]})

    def shape(self, threshold, *, sort="y"):
        require(type(threshold) is int and sort in ("x", "y"), "integer threshold and fixed sort")
        target = self.m.collection
        predicate = {"x": {"$gt": threshold}}
        if self.command == "find":
            op = {"find": target, "filter": predicate, "sort": {sort: 1, "_id": 1}}
        elif self.command == "distinct":
            op = {"distinct": target, "key": "y", "query": predicate}
        else:
            op = {"aggregate": target, "pipeline": [{"$match": predicate}, {"$sort": {sort: 1, "_id": 1}}],
                  "cursor": {}}
        return {**op, "$db": self.m.database}

    def admin(self, rule, command, expect):
        self.m.steps.append(Step((*WIRE, rule), {**deepcopy(command), "$db": "admin"}, expect))

    def insert_settings(self, threshold, settings):
        require(self.current is None, "one active shape")
        representative = self.shape(threshold)
        self.current = {"representativeQuery": representative, "settings": deepcopy(settings)}
        self.admin("shape.create", {"setQuerySettings": representative, "settings": settings},
                   ok(queryShapeHash=Bind(IDENTITY.name, Kind.HEX), **self.current))

    def reject(self):
        self.insert_settings(2, {"reject": True})

    def hinted(self):
        require(self.command == "find", "find index setting")
        self.insert_settings(2, {"indexHints": [{"ns": self.namespace, "allowedIndexes": ["by_x"]}],
                                 "queryFramework": "classic", "comment": "eligible index"})

    def inventory(self, debug=None, *, restarted=False):
        require(debug is None or type(debug) is bool, "boolean debugging flag")
        stage = {} if debug is None else {"showDebugQueryShape": debug}
        rows = []
        if self.current:
            doc = {"queryShapeHash": IDENTITY, **deepcopy(self.current)}
            if debug:
                require(self.command == "find", "debug shape for find")
                doc["debugQueryShape"] = Contains({"cmdNs": self.namespace, "command": "find",
                                                   "filter": {"x": {"$gt": "?number"}}, "sort": {"y": 1, "_id": 1}})
            rows.append(Contains(doc, () if debug else ("debugQueryShape",)))
        self.admin("shape.debug" if debug else "shape.list",
                   {"aggregate": 1, "pipeline": [{"$querySettings": stage}], "cursor": {}},
                   ok(cursor=Contains({"firstBatch": rows, "id": Long(0), "ns": NamespaceIn("admin")})))
        if restarted:
            step = self.m.steps[-1]
            self.m.steps[-1] = replace(step, rules=(*step.rules, "shape.restart"))

    def reopen(self):
        self.m.issue({"fsync": 1, "lock": False})
        self.m.steps.append(recovery_wait(self.current is not None))
        self.inventory(restarted=True)

    def read(self, threshold, *, different=False):
        require(not different or self.command == "find", "vary the sort field on find")
        request = self.shape(threshold, sort="x" if different else "y")
        if self.current and self.current["settings"].get("reject") is True and not different:
            self.m.steps.append(Step((*WIRE, "shape.rejected"), request, fail(411)))
            return
        request.pop("$db")
        self.m.issue(request)
        step = self.m.steps[-1]
        self.m.steps[-1] = replace(step, rules=(*step.rules, "shape.read"))

    def explain(self):
        require(self.current and self.command == "find", "active find shape")
        cmd = self.shape(1)
        cmd.pop("$db")
        step = explain(self.m, cmd, "queryPlanner")
        body = dict(step.expect.fields)
        planner = body["queryPlanner"]
        settings = deepcopy(self.current["settings"])
        if "indexHints" in settings:
            # A single namespace is expressible as an object or a list.
            single = {**settings, "indexHints": settings["indexHints"][0]}
            settings = OneOf((Contains(settings), Contains(single)))
        body["queryShapeHash"] = IDENTITY
        body["queryPlanner"] = replace(planner, fields={**planner.fields, "querySettings": settings})
        self.m.steps.append(replace(step, rules=(*step.rules, "shape.explain"),
                                    expect=replace(step.expect, fields=body)))

    def reset(self, *, only_flag=False):
        require(self.current and self.current["settings"] == {"reject": True}, "rejected query shape")
        settings = {"reject": False}
        if not only_flag:
            settings["queryFramework"] = "classic"
        request = {"setQuerySettings": IDENTITY, "settings": settings}
        if only_flag:
            self.admin("shape.empty", request, fail())
        else:
            # A default false flag may be omitted. It may never stay true.
            options = Contains({"queryFramework": "classic", "reject": IfPresent(False)})
            self.current["settings"] = options.fields
            self.admin("shape.enable", request, ok(queryShapeHash=IDENTITY, settings=options))

    def remove(self, *, by_hash):
        require(self.current and type(by_hash) is bool, "remove known settings")
        selector = IDENTITY if by_hash else self.shape(10)
        self.admin("shape.delete", {"removeQuerySettings": selector}, ok())
        self.current = None

    def finish(self):
        return self.m.finish()


def rejected(command):
    s = Settings("reject_" + command, command)
    s.inventory()
    s.reject()
    s.inventory()
    s.read(3)
    if command == "find":
        s.read(2, different=True)
        s.explain()
        s.inventory(debug=True)
    s.remove(by_hash=True)
    s.inventory()
    s.read(1)
    return s.finish()


def hints():
    s = Settings("hints")
    s.hinted()
    s.inventory(debug=False)
    s.inventory(debug=True)
    s.explain()
    s.read(1)
    s.remove(by_hash=False)
    s.inventory()
    s.read(3)
    return s.finish()


def precedence():
    s = Settings("precedence")
    q = {"find": s.m.collection, "filter": {"x": {"$gt": 2}}, "$db": s.m.database}
    hint = {"ns": s.namespace, "allowedIndexes": [{"$natural": 1}]}
    requested = {"queryFramework": "classic", "indexHints": hint}
    settings = OneOf((Contains(requested), Contains({**requested, "indexHints": [hint]})))
    s.admin("shape.natural", {"setQuerySettings": q, "settings": requested},
            ok(queryShapeHash=Bind(IDENTITY.name, Kind.HEX), settings=settings, representativeQuery=q))
    cmd = {"find": s.m.collection, "filter": {"x": {"$gt": 3}}}
    step = explain(s.m, {**cmd, "hint": "by_x"}, "queryPlanner")
    planner = step.expect.fields["queryPlanner"]
    details = {**planner.fields, "querySettings": settings, "indexFilterSet": False,
               "winningPlan": OneOf((Contains({"stage": "COLLSCAN"}, ("queryPlan",)),
                                     Contains({"queryPlan": Contains({"stage": "COLLSCAN"})})))}
    result = {**step.expect.fields, "queryPlanner": Contains(details), "queryShapeHash": IDENTITY}
    s.m.steps.append(replace(step, rules=(*step.rules, "shape.precedence"),
                             expect=replace(step.expect, fields=result)))
    s.m.issue(cmd)
    read = s.m.steps[-1]
    s.m.steps[-1] = replace(read, rules=(*read.rules, "shape.ignored_hint"),
                            request={**cmd, "hint": "absent_index", "$db": s.m.database})
    s.admin("shape.delete", {"removeQuerySettings": IDENTITY}, ok())
    s.m.issue({**cmd, "hint": "absent_index"})
    return s.finish()


def reset(only_flag):
    s = Settings("empty" if only_flag else "enable")
    s.reject()
    s.reset(only_flag=only_flag)
    s.inventory()
    s.read(2)
    s.remove(by_hash=False)
    s.inventory()
    return s.finish()


def unsupported():
    shape = {"find": "items", "filter": {"x": {"$gt": 1}}, "$db": "shape"}
    return History("shape_standalone", (
        Step((*WIRE, "shape.local"), {"setQuerySettings": shape, "settings": {"reject": True},
                                     "$db": "admin"}, fail()),
        Step((*WIRE, "shape.local"), {"removeQuerySettings": shape, "$db": "admin"}, fail()),
    ))


def histories():
    for command in ("find", "distinct", "aggregate"):
        yield rejected(command)
    yield hints()
    yield precedence()
    yield reset(only_flag=True)
    yield reset(only_flag=False)


def recovery_wait(installed):
    # Configuration is already durable. Never issue replSetInitiate twice.
    return replace(bootstrap().steps[1], reopen_before=True,
                   preserve=(IDENTITY.name,) if installed else ())


def recovery():
    s = Settings("restart")
    s.reject()
    s.inventory()
    s.reopen()
    s.read(3)
    s.remove(by_hash=True)
    s.reopen()
    s.read(3)
    return s.finish()


def clients():
    s = Settings("driver")
    s.reject()
    s.inventory(debug=True)
    s.remove(by_hash=False)
    s.inventory()
    # Settings are collection-independent catalog operations and do not
    # require materializing an example collection.
    yield simple_admin("settings-shape", "client.query_settings", s.finish().steps[2:])
