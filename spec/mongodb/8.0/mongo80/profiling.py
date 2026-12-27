"""Database-local profiling controls and process-wide sampling controls."""

from dataclasses import replace

from .client import ComparedCall, simple_commands
from .model import Model
from .terms import Contains, History, Long, Number, OneOf, SourceReview, Step, TextIncludes, fail, ok, require


WIRE = ("wire.frame", "wire.body")
DEFAULT = "profile_work"
OTHER = "profile_neighbor"
NOTE = TextIncludes(("filter", "slowms", "sampleRate"))


class Profiler:
    def __init__(self, name):
        self.name = "profile_" + name
        self.steps = []
        self.shared = {"slowms": 100, "sampleRate": 1.0}
        self.levels = {}
        self.filters = {}

    def settings(self, db):
        state = {"was": Number(self.levels.get(db, 0), True),
                 "slowms": Number(self.shared["slowms"], True),
                 "sampleRate": Number(self.shared["sampleRate"])}
        result = ok(**state)
        if db not in self.filters:
            return Contains(result.fields, (*result.absent, "filter", "note"))
        op = self.filters[db]
        # Both spellings have exactly the selected equality meaning.
        predicate = OneOf(({"op": op}, {"op": {"$eq": op}}))
        return ok(**state, filter=predicate, note=NOTE)

    def configure(self, level, *, db=DEFAULT, **opts):
        require(db in (DEFAULT, OTHER) and type(level) is int, "integer level on a private database")
        require(set(opts) <= {"slowms", "sampleRate", "filter"}, "profiling options")
        rules = []
        if not self.steps:
            rules.append("profile.defaults")
        review = None
        if level == -1:
            require(not opts, "query settings without changes")
            rules.append("profile.query")
            result = self.settings(db)
        elif level not in (0, 1, 2):
            require(level == 3 and not opts, "unmodeled level")
            # Only the three actual levels are documented. A command
            # argument need not itself be a level (for example a query).
            rules.append("profile.no_change")
            review = SourceReview("profile.level", fail())
            result = OneOf((fail(), self.settings(db)))
        elif "filter" in opts and opts["filter"] is None:
            require(set(opts) == {"filter"}, "isolated null filter")
            rules.append("profile.null_filter")
            result = fail()
        elif "sampleRate" in opts and not 0 <= opts["sampleRate"] <= 1:
            require(set(opts) == {"sampleRate"} and type(opts["sampleRate"]) is float, "isolated invalid rate")
            rules.append("profile.rate")
            result = fail()
        else:
            result = self.settings(db)
            rules.append("profile.previous")
            if self.levels and any(d != db for d in self.levels):
                rules.append("profile.scope")
            if db in self.filters:
                rules.append("profile.describe")
            elif "filter" in opts:
                rules.append("profile.note_change")
                review = SourceReview("profile.note", result)
                result = replace(result, fields={**result.fields, "note": NOTE},
                                 absent=tuple(key for key in result.absent if key != "note"))
            self.levels[db] = level
            if "slowms" in opts:
                require(type(opts["slowms"]) is int and 0 <= opts["slowms"] < 2**31, "bounded threshold")
                self.shared["slowms"] = opts["slowms"]
                rules.append("profile.slow")
            if "sampleRate" in opts:
                require(type(opts["sampleRate"]) is float, "double sample rate")
                self.shared["sampleRate"] = opts["sampleRate"]
                rules.append("profile.rate")
            if "filter" in opts:
                if opts["filter"] == "unset":
                    self.filters.pop(db, None)
                    rules.append("profile.unset")
                else:
                    require(opts["filter"] in ({"op": "query"}, {"op": "insert"}), "single equality filter")
                    self.filters[db] = opts["filter"]["op"]
                    rules.append("profile.filter")
        invalid = "filter" if "profile.null_filter" in rules else None
        self.steps.append(Step((*WIRE, *rules), {"profile": level, **opts, "$db": db}, result,
                               review=review, invalid_type=invalid))

    def catalog(self):
        request = {"listCollections": 1, "filter": {"name": "system.profile"}, "$db": DEFAULT}
        row = Contains({"name": "system.profile", "type": "collection", "options": Contains({"capped": True})})
        cursor = Contains({"id": Long(0), "firstBatch": [row]})
        self.steps.append(Step((*WIRE, "profile.catalog"), request, ok(cursor=cursor)))

    def captures(self, op):
        level = self.levels.get(DEFAULT, 0)
        if level == 1:
            if DEFAULT in self.filters:
                return self.filters[DEFAULT] == op
            require(self.shared["sampleRate"] == 0.0, "probabilistic capture is not deterministic")
        return level == 2

    def exercise(self):
        # Use a fresh real namespace. Only inspect its reads after disabling
        # profiling, excluding housekeeping commands from the observation.
        collection = "samples"
        namespace = DEFAULT + "." + collection
        source = Model(self.name, collection, DEFAULT)
        source.issue({"insert": collection, "documents": [{"_id": 1}]})
        captured = self.captures("query")
        source.issue({"find": collection, "filter": {"_id": 1}})
        self.steps.extend(source.steps)
        self.configure(0, filter="unset")
        source.issue({"find": collection, "filter": {"_id": 1}})
        self.steps.append(source.steps[-1])
        result = [{"ns": namespace, "op": "query"}] if captured else []
        request = {"find": "system.profile", "filter": {"ns": namespace, "op": "query"},
                   "projection": {"_id": 0, "ns": 1, "op": 1}, "$db": DEFAULT}
        cursor = Contains({"id": Long(0), "ns": DEFAULT + ".system.profile", "firstBatch": result})
        rule = "profile.capture" if captured else "profile.exclude"
        self.steps.append(Step((*WIRE, rule, "profile.disabled"), request, ok(cursor=cursor)))

    def finish(self):
        return History(self.name, tuple(self.steps))

    def storage_effects(self):
        # Separate state witnesses prevent a metadata failure in the full
        # history from masking the collection effects. Keep the full history.
        steps = tuple(replace(s, rules=(*WIRE, "profile.activate"), expect=ok(), review=None)
                      if s.command == "profile" else s for s in self.steps)
        return History(self.name + "_records", steps)


def controls():
    p = Profiler("controls")
    p.configure(1, slowms=321, sampleRate=0.25, filter={"op": "query"})
    p.configure(0, db=OTHER, sampleRate=0.0)
    p.configure(1, db=OTHER, slowms=500)
    p.configure(1, filter="unset")
    p.configure(2, sampleRate=1.0)
    p.configure(0, db=OTHER, slowms=100)
    p.configure(0)
    return p.finish()


def histories():
    yield controls()
    p = Profiler("invalid")
    p.configure(0)
    for rate in (-0.5, 1.5):
        p.configure(1, sampleRate=rate)
        p.configure(0)
    p.configure(3)
    p.configure(0)
    yield p.finish()
    p = Profiler("inspection")
    p.configure(-1)
    p.configure(1, slowms=325, sampleRate=0.25, filter={"op": "query"})
    p.configure(-1)
    p.configure(3)
    p.configure(-1)
    p.configure(0, filter=None)
    p.configure(-1)
    p.configure(0, filter="unset")
    p.configure(-1)
    yield p.finish()
    p = Profiler("catalog")
    p.configure(1)
    p.catalog()
    p.configure(0)
    yield p.finish()
    for case, level, options in (
        ("included", 1, {"filter": {"op": "query"}}),
        ("excluded", 1, {"filter": {"op": "insert"}}),
        ("unsampled", 1, {}),
        ("all", 2, {"filter": {"op": "insert"}}),
    ):
        p = Profiler(case)
        p.configure(level, slowms=1000000, sampleRate=0.0, **options)
        p.exercise()
        yield p.finish()
        yield p.storage_effects()


def clients():
    p = controls()
    plan = simple_commands(p.name, "client.profile_result", (replace(s, review=None) for s in p.steps))
    calls = []
    for cmd, call in zip(p.steps, plan.steps, strict=True):
        if cmd.review:
            expected = Contains({"success": True, "reply": cmd.review.expect}, ("error",))
            call = ComparedCall.alongside(call, "client.profiling", expected)
        calls.append(call)
    yield replace(plan, steps=tuple(calls))
