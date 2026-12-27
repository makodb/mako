"""Read-only views over ordinary same-database sources, evaluated at read time."""

from copy import deepcopy
from dataclasses import dataclass, replace

from . import aggregation, collation
from .model import Model
from .query import simple
from .terms import Bag, Contains, History, Kind, Long, Number, OneOf, SourceReview, Step, fail, ok, require


@dataclass(frozen=True)
class Definition:
    source: str
    pipeline: list
    comparison: dict | None


def has_output(stages):
    require(type(stages) is list, "an array of stages")
    for stage in stages:
        require(type(stage) is dict and len(stage) == 1, "one stage per object")
        op, arg = next(iter(stage.items()))
        if op in ("$out", "$merge"):
            simple(arg)
            return True
        if op == "$facet" and type(arg) is dict:
            if any(has_output(p) for p in arg.values()):
                return True
        if op == "$lookup" and type(arg) is dict and "pipeline" in arg:
            if has_output(arg["pipeline"]):
                return True
    return False


def write_error(name):
    if name == "findAndModify":
        return fail()
    require(name in ("insert", "update", "delete"), "single write statement")
    error = Contains({"index": Number(0, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
    fields = {"ok": Number(1), "n": Number(0, True), "writeErrors": [error]}
    if name == "update":
        fields["nModified"] = Number(0, True)
    return OneOf((fail(), Contains(fields, ("upserted", "writeConcernError"))))


class Views:
    def __init__(self, name):
        self.name = "views_" + name
        self.db = "catalog_" + self.name
        self.bases = {}
        self.views = {}
        self.steps = []
        self.handles = 0

    def issue(self, name, request, **options):
        require(name not in self.views, "use view operations")
        model = deepcopy(self.bases[name]) if name in self.bases else Model(self.name, name, self.db)
        require(model.issue(request, **options) is None, "base cursors must close in one batch")
        self.bases[name] = model
        self.steps.append(model.steps[-1])

    def step(self, request, expect, *rules):
        self.steps.append(Step(("wire.frame", "wire.body", *rules),
                               {**deepcopy(request), "$db": self.db}, expect))

    def rows(self, name, definitions=None, seen=()):
        definitions = self.views if definitions is None else definitions
        require(name not in seen and len(seen) <= 4, "acyclic finite chain")
        if name in self.bases:
            model = self.bases[name]
            require(model.state.catalog.exists, "live base")
            return deepcopy(list(model.state.data.values()))
        require(name in definitions, "known view")
        view = definitions[name]
        rows = self.rows(view.source, definitions, (*seen, name))
        result = aggregation.pipeline(rows, view.pipeline, set(), mode=view.comparison)
        result = result.members if type(result) is Bag else result
        require(all(type(r.get("_id")) is int for r in result)
                and len({r["_id"] for r in result}) == len(result), "unambiguous view identifiers")
        return result

    def define(self, name, source, stages, *, modify=False, compare=None):
        simple(name)
        simple(source)
        require(name not in self.bases and (name in self.views) == modify, "new or existing view")
        require(source in self.bases or source in self.views, "same database source")
        require(not modify or compare is None, "fixed comparison on collMod")
        command = "collMod" if modify else "create"
        request = {command: name, "viewOn": source, "pipeline": stages}
        mode = self.views[name].comparison if modify else None
        rules = ["view.modify" if modify else "view.define"]
        if stages is None:
            require(not modify, "omitted pipeline only on view creation")
            del request["pipeline"]
            stages = []
            rules.append("view.default_pipeline")
        if compare is not None:
            request["collation"] = collation.validate(compare)
            mode = None if compare["locale"] == "simple" else deepcopy(compare)
            rules.append("view.comparison")
        if source in self.views:
            if mode != self.views[source].comparison:
                self.step(request, fail(), "view.incompatible")
                return
            rules.append("view.chain")
        if has_output(stages):
            self.step(request, fail(), "view.no_output")
            return
        candidate = {**self.views, name: Definition(source, deepcopy(stages), mode)}
        self.rows(name, candidate)
        self.views = candidate
        self.step(request, ok(), *rules)

    def describe(self, name, names=False):
        require(name not in self.bases and type(names) is bool, "view metadata")
        request = {"listCollections": 1, "filter": {"name": name}, "nameOnly": names}
        rows = []
        if name in self.views:
            view = self.views[name]
            row = {"name": name, "type": "view"}
            if not names:
                opts = {"viewOn": view.source, "pipeline": deepcopy(view.pipeline)}
                if view.comparison:
                    opts["collation"] = Contains(view.comparison)
                row = Contains({**row, "options": Contains(opts), "info": Contains({"readOnly": True})})
            rows.append(row)
        cursor = Contains({"ns": Kind.NONEMPTY, "id": Long(0), "firstBatch": rows})
        self.step(request, ok(cursor=cursor), "view.describe")

    def model(self, name):
        require(name in self.views, "existing view")
        m = Model(self.name, name, self.db)
        m.state.data = {d["_id"]: d for d in self.rows(name)}
        m.state.catalog.exists = True
        m.state.catalog.default_collation = self.views[name].comparison
        m.state.handles = self.handles
        return m

    def read(self, request, *, reopen=False):
        command = next(iter(request))
        require(command in ("find", "count", "distinct", "aggregate"), "ordinary view reads")
        name = request[command]
        m = self.model(name)
        if "collation" in request:
            mode = collation.validate(request["collation"])
            if mode != (self.views[name].comparison or {"locale": "simple"}):
                self.step(request, fail(), "view.override")
                return
        if reopen:
            require(self.steps and self.steps[-1].command == "fsync", "restart at a durable boundary")
            m.state.durable = True
        handle = m.issue(request, reopen_before=reopen)
        first = m.steps[-1]
        rules = [*first.rules, "view.read"]
        if command == "find" and request.get("singleBatch") and request.get("batchSize") == 1:
            if "limit" not in request:
                require(not handle and not reopen, "closed view cursor probe")
                rejected = Contains(fail().fields, ("cursor",))
                self.steps.append(replace(first, rules=("wire.frame", "wire.body", "wire.bson", "view.closed"),
                                          expect=OneOf((first.expect, rejected)),
                                          review=SourceReview("view.single_accept", first.expect)))
                return
            require(request["limit"] == 1, "single result")
            rules.append("view.single")
        if handle:
            more = {"getMore": handle, "collection": name, "batchSize": 100}
            require(m.issue(more) is None, "one continuation")
        self.steps.append(replace(first, rules=tuple(rules)))
        if handle:
            self.steps.append(m.steps[-1])
        self.handles = m.state.handles

    def reject_write(self, request):
        command = next(iter(request))
        require(command in ("insert", "update", "delete", "findAndModify"), "ordinary write")
        if command != "findAndModify":
            key = "documents" if command == "insert" else command + "s"
            require(type(request.get(key)) is list and len(request[key]) == 1, "isolated statement")
        trial = self.model(request[command])
        trial.issue(request)
        fields = trial.steps[-1].expect.fields
        require("writeErrors" not in fields and fields.get("ok") == Number(1), "valid base write")
        self.step(request, write_error(command), "view.read_only")

    def restricted(self, name):
        require(name in self.views, "existing view")
        for projection in ({"items": {"$slice": 1}}, {"items": {"$elemMatch": {"$gt": 1}}},
                           {"items.$": 1}):
            self.step({"find": name, "filter": {"items": 2}, "projection": projection},
                      fail(), "view.projection")
        self.steps.append(Step(("wire.frame", "wire.body", "view.rename"),
                               {"renameCollection": self.db + "." + name, "to": self.db + ".renamed",
                                "$db": "admin"}, fail()))

    def natural(self, name):
        require(name in self.views, "existing view")
        docs = self.rows(name)
        require(1 <= len(docs) < 101, "one small batch")
        cursor = Contains({"id": Long(0), "ns": self.db + "." + name, "firstBatch": Bag(docs)})
        for option in ("sort", "hint"):
            request = {"find": name, option: {"$natural": 1}, "$db": self.db}
            comparison = SourceReview("view.natural", fail()) if option == "sort" else None
            self.steps.append(Step(("wire.frame", "wire.body", "wire.bson", "view.natural_rows"), request,
                                   ok(cursor=cursor), review=comparison))

    def drop(self, name):
        require(name in self.views and all(v.source != name for v in self.views.values()),
                "drop leaf view")
        del self.views[name]
        self.step({"drop": name}, ok(), "view.drop")

    def finish(self):
        return History(self.name, tuple(self.steps))
