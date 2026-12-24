"""The Stable API v1 is an option on MongoDB 8.0 requests."""

from dataclasses import replace

from .histories import seed
from .model import Model
from .query import fields
from .terms import Binary, Contains, OneOf, SourceReview, Step, fail, ok, require


API_KEYS = ("apiVersion", "apiStrict", "apiDeprecationErrors")
V1 = {"apiVersion": "1"}
STRICT = {**V1, "apiStrict": True}
ERRORS = {
    "api.required": (72, "InvalidOptions"),
    "api.version": (322, "APIVersionError"),
    "api.strict": (323, "APIStrictError"),
    "api.cursor": (347, "APIMismatchError"),
}


def error(rule):
    code, name = ERRORS[rule]
    return Contains({**fail(code).fields, "codeName": name})


def classify(request, params, allowed, excluded):
    fields(params, [], API_KEYS)
    for key in API_KEYS[1:]:
        require(key not in params or type(params[key]) is bool, "boolean API option")
    if "apiVersion" not in params:
        require(params, "explicit versioning options")
        return "api.required" if any(params.values()) else "api.flag_presence"
    require(type(params["apiVersion"]) is str, "string API version")
    if params["apiVersion"] != "1":
        return "api.version"
    if params.get("apiStrict"):
        if next(iter(request)) not in allowed:
            return "api.strict"
        if any(next(iter(stage)) in excluded for stage in request.get("pipeline", [])):
            return "api.strict"
    return None


class Versioned:
    def __init__(self, name, catalog, *, database="contract"):
        self.model = Model("stable-" + name, "stable_" + name, database)
        self.collection = self.model.collection
        self.allowed = {e["symbol"] for e in catalog if e["role"] == "dbcommand" and e["v1"]}
        self.excluded = {e["symbol"] for e in catalog if e["role"] == "pipeline" and not e["v1"]}
        self.cursors = {}

    def issue(self, request, params=STRICT):
        command = next(iter(request))
        require(not set(request).intersection(API_KEYS), "supply options separately")
        reason = None if params == {} else classify(request, params, self.allowed, self.excluded)
        previous = request.get("getMore")
        if previous is not None:
            require(previous in self.cursors and not reason, "unbound or invalid continuation")
            if params != self.cursors[previous]:
                reason = "api.cursor"
        if reason:
            body = {**request, **params, "$db": self.model.database}
            review = None
            expected = fail(4886600) if reason in ("api.required", "api.flag_presence") else error(reason)
            if reason == "api.required":
                review = SourceReview(reason, error(reason))
                reason = "api.missing"
            self.model.steps.append(Step(("wire.frame", "wire.body", reason), body, expected,
                                         review=review))
            return None
        handle = self.model.issue(request)
        step = self.model.steps.pop()
        rules = list(step.rules)
        if params:
            rules.append("api.v1")
        if command == "getMore":
            rules.append("api.cursor")
            del self.cursors[previous]
        if handle:
            self.cursors[handle] = dict(params)
        self.model.steps.append(replace(step, rules=tuple(rules), request={**step.request, **params}))
        return handle

    def release(self, handle):
        # The mismatch clause does not constrain whether the server already
        # discarded the cursor. Request cleanup using the original parameters.
        params = self.cursors.pop(handle)
        self.model.issue({"killCursors": self.collection, "cursors": [handle]})
        step = self.model.steps.pop()
        absent = ok(cursorsKilled=[], cursorsNotFound=[handle], cursorsAlive=[], cursorsUnknown=[])
        self.model.steps.append(replace(step, rules=("wire.frame", "wire.body", "api.cursor_cleanup"),
                                        request={**step.request, **params}, expect=OneOf((step.expect, absent))))

    def finish(self):
        require(not self.cursors, "unreleased API cursor")
        return self.model.finish()


def histories(catalog):
    m = Versioned("options", catalog)
    c = m.collection
    m.issue({"hello": 1})
    m.issue({"ping": 1}, V1)
    m.issue({"ping": 1}, {**V1, "apiStrict": False, "apiDeprecationErrors": False})
    for i, invalid in enumerate(({"apiVersion": "99"}, {"apiStrict": True}, {"apiDeprecationErrors": True},
                                {"apiStrict": False}, {"apiDeprecationErrors": False})):
        m.issue({"ping": 1}, invalid)
        m.issue({"insert": c, "documents": [{"_id": i + 10}]}, invalid)
    m.issue({"insert": c, "documents": seed()}, {**STRICT, "apiDeprecationErrors": True})
    m.issue({"update": c, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 1}}}]})
    m.issue({"find": c, "sort": {"_id": 1}})
    distinct = {"distinct": c, "key": "group", "query": {}}
    m.issue(distinct)
    m.issue(distinct, V1)
    m.issue({"aggregate": c, "pipeline": [{"$indexStats": {}}], "cursor": {}})
    yield m.finish()

    yield from parameter_types()
    yield from unstable_fields()
    yield from bulk_v1()

    m = Versioned("cursors", catalog)
    c = m.collection
    m.issue({"insert": c, "documents": seed()})
    request = {"find": c, "sort": {"_id": 1}, "batchSize": 2}
    handle = m.issue(request)
    m.issue({"getMore": handle, "collection": c})
    handle = m.issue(request)
    m.issue({"getMore": handle, "collection": c}, V1)
    m.release(handle)
    yield m.finish()


def parameter_types():
    m = Model("stable-types", "stable_types")
    for field, wrong, valid in (("apiVersion", 1.0, "1"), ("apiStrict", "true", True),
                                ("apiDeprecationErrors", "false", False)):
        for value, expected in ((wrong, fail(14)), (valid, ok())):
            body = {"ping": 1, **V1, field: value, "$db": m.database}
            m.steps.append(Step(("wire.frame", "wire.body", "api.types"), body, expected))
    m.issue({"ping": 1})
    yield m.finish()


def unstable_fields():
    aggregate = {"isMapReduceCommand": False, "$_requestReshardingResumeToken": False,
                 "explain": True, "runtimeConstants": {"a": 1}, "collectionUUID": Binary(bytes(range(16)), 4)}
    find = {"min": {"a": 1}, "max": {"a": 1}, "returnKey": False, "noCursorTimeout": False,
            "showRecordId": False, "tailable": False, "oplogReplay": False, "awaitData": False,
            "readOnce": False, "allowSpeculativeMajorityRead": False, "$_requestResumeToken": False,
            "$_resumeAfter": {}}
    for name, fields in (("aggregate", aggregate), ("find", find)):
        m = Model("stable-unstable-" + name, "api_fields_" + name)
        m.issue({"insert": m.collection, "documents": [{"_id": 1, "a": 1}]})
        request = {name: m.collection}
        if name == "aggregate":
            request.update(pipeline=[], cursor={})
        for key, value in fields.items():
            body = {**request, **STRICT, key: value, "$db": m.database}
            m.steps.append(Step(("wire.frame", "wire.body", "api.field"), body, error("api.strict")))
        m.issue({"find": m.collection, "filter": {}})
        yield m.finish()


def bulk_v1():
    from .bulk import Bulk
    for sequences in (False, True):
        m = Bulk("stable_bulk_" + ("sequences" if sequences else "inline"))
        ops = [{"insert": 0, "document": {"_id": 1, "n": 0}}, {"insert": 1, "document": {"_id": 2}},
               {"update": 0, "filter": {"_id": 1}, "updateMods": {"$inc": {"n": 1}}},
               {"delete": 1, "filter": {"_id": 2}, "multi": False}]
        m.issue(ops, ordered=True, sequences=sequences, errors_only=False)
        call = m.steps.pop()
        body = {**call.request, **STRICT, "apiDeprecationErrors": True}
        forbidden = {**body, "bypassEmptyTsReplacement": False}
        rules = ("wire.frame", "wire.body", "api.bulk_unstable")
        m.steps.append(Step(rules, forbidden, error("api.strict"), call.sequence))
        m.steps.append(replace(call, request=body, rules=(*call.rules, "api.bulk")))
        yield m.finish()
