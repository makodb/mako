"""Logical distinct values and independently sourced 8.0 index exceptions."""

from . import decimal128, stable_client
from .bson_types import comparison_key
from .client import Call, ClientHistory, ComparedCall
from .operator_trials import server_failure, simple_command
from .predicate import members, path_values, predicate
from .terms import Bag, Contains, History, Number, OneOf, OrderedDocument, SourceReview, Step
from .terms import TextIncludes, Undefined, ok, require, same_pattern


SUITE = "distinct-values"


def value(item):
    """Decode only the literal constructors in the release test."""
    if type(item) is list:
        return [value(x) for x in item]
    if type(item) is dict:
        if item == {"$undefined": True}:
            return Undefined()
        if list(item) == ["$numberDecimal"]:
            return decimal128.parse(item["$numberDecimal"])
        if list(item) == ["$numberInt"]:
            return int(item["$numberInt"])
        return {k: value(v) for k, v in item.items()}
    return item


def ordered(item):
    if type(item) is dict:
        return OrderedDocument({k: ordered(v) for k, v in item.items()})
    if type(item) is list:
        return [ordered(v) for v in item]
    return item


def logical(docs, key, query):
    """Match documents first. Flatten just one level at the leaf."""
    select = predicate(query, set())
    groups = {}
    for doc in docs:
        if not select(doc):
            continue
        for v in members(path_values(doc, key.split("."))):
            group = groups.setdefault(comparison_key(v), [])
            if not any(same_pattern(x, v) for x in group):
                group.append(v)
    return groups


def required(groups):
    # Preserve the type of one actual contributor for each comparison class.
    return Bag([ordered(v[0]) if len(v) == 1 else OneOf(tuple(map(ordered, v))) for v in groups.values()])


def example(row):
    docs = [{"_id": i, **value(doc)} for i, doc in enumerate(row["docs"])]
    key, query = row["field"], value(row.get("filter", {}))
    groups = logical(docs, key, query)
    keys = list(map(comparison_key, value(row["result"])))
    require(len(keys) == len(groups) and set(keys) == groups.keys(), "release collection projection")
    indexed = None
    if "resultWithIndex" in row:
        alternate = value(row["resultWithIndex"])
        other = list(map(comparison_key, alternate))
        require(len(set(other)) == len(other) and set(other) != groups.keys(), "different indexed projection")
        indexed = Bag(list(map(ordered, alternate)))
    return docs, key, query, required(groups), indexed


class Schedule:
    def __init__(self, label, driver):
        self.driver = driver
        self.name = "distinct_" + label
        self.table = ("dc_" if driver else "dw_") + label
        self.steps = []

    def issue(self, action, body, reply, alternate=None, *, error=False):
        prefix = "client.distinct_" if self.driver else "distinct."
        rule = prefix + action
        review = SourceReview(prefix + "independent", alternate) if alternate is not None else None
        step = Step(("wire.frame", "wire.body", rule), {**body, "$db": "contract"}, reply, review=review)
        if not self.driver:
            self.steps.append(step)
            return
        request, started = simple_command(step, "standalone")

        def result(prediction):
            if error:
                return server_failure(prediction, started)
            return Contains({"events": [started], "success": True, "reply": prediction}, ("error",))

        call = Call(("client.monitor", rule), step.command, request, result(reply))
        if review:
            call = ComparedCall.alongside(call, review.rule, result(review.expect))
        self.steps.append(stable_client.annotate(call, None))

    def load(self, docs):
        if docs:
            self.issue("setup", {"insert": self.table, "documents": docs}, ok(n=len(docs)))
        else:
            self.issue("setup", {"create": self.table}, ok())

    def index(self, key, *, sparse=False):
        name = "_".join(f"{f}_{v}" for f, v in key.items())
        spec = {"name": name, "key": key, **({"sparse": True} if sparse else {})}
        self.issue("setup", {"createIndexes": self.table, "indexes": [spec]}, ok())

    def read(self, key, query, expected, *, indexed=None, view=None, hint=None):
        request = {"distinct": view or self.table, "key": key, "query": query}
        if hint is not None:
            request["hint"] = hint
        if indexed is not None:
            self.issue("indexed", request, ok(values=indexed), ok(values=expected))
        else:
            self.issue("values", request, ok(values=expected))

    def finish(self):
        if self.driver:
            return ClientHistory("driver-" + self.name, tuple(self.steps))
        return History(self.name, tuple(self.steps))


def trial(row, driver, view):
    docs, key, query, values, indexed = example(row)
    label = ("view_" if view else "table_") + str(row["case"])
    s = Schedule(label, driver)
    s.load(docs)
    if view:
        target = s.table + "_v"
        s.issue("setup", {"create": target, "viewOn": s.table, "pipeline": []}, ok())
        s.read(key, query, values, view=target)
    else:
        s.read(key, query, values)
        s.index(row.get("index", {key: 1}))
        s.read(key, query, values, hint={"$natural": 1})
        s.read(key, query, values, indexed=indexed)
    return s.finish()


def multikey(driver):
    s = Schedule("multikey", driver)
    docs = [{"a": {"b": {"c": i}}} for i in (1, 2, 3)]
    docs.extend([{"a": {"b": {"notRelevant": 3}}}, {"a": {"notRelevant": 3}},
                 {"a": {"b": [{"c": 4}, {"c": 5}]}}, {"a": {"b": [{"c": 4}, {"c": 6}]}},
                 {"a": {"b": {"c": []}}}])
    s.load([{"_id": i, **doc} for i, doc in enumerate(docs)])
    for path, extra, query in (("a.b.c", [None, Undefined()], 4), ("a.b", [None], {"$type": "array"})):
        values = required(logical(docs, path, {}))
        s.index({path: 1})
        s.read(path, {}, values, hint={"$natural": 1})
        s.read(path, {}, values, indexed=Bag([*values.members, *extra]))
        s.read(path, {path: query}, required(logical(docs, path, {path: query})))
    key = "a.b.0"
    s.read(key, {}, Bag([ordered({"c": 4})]))
    s.index({key: 1})
    s.load([{"_id": 9, "a": {"b": {"0": "hello world"}}}])
    s.read(key, {}, Bag([ordered({"c": 4}), "hello world"]))
    s.read(key, {key: {"$type": "object"}}, Bag([ordered({"c": 4})]))
    return s.finish()


def hints(driver):
    s = Schedule("hints", driver)
    rows = [{"a": 1, "b": 2}, {"a": 1, "b": 2, "c": 3}, {"a": 2, "b": 2, "d": 3}, {"a": 1, "b": 2}]
    s.load([{"_id": i, **row} for i, row in enumerate(rows)])
    for key in ("a", "b", "x"):
        s.index({key: 1}, sparse=key == "x")
    query = {"a": 1, "b": 2}
    for hint in ({"a": 1}, "a_1", {"b": 1}, "b_1", {"$natural": 1}):
        s.read("a", query, Bag([1]), hint=hint)
    for hint in ({"x": 1}, "x_1"):
        s.read("a", query, Bag([]), hint=hint)
    error = Contains({"ok": Number(0), "code": 2,
                      "errmsg": TextIncludes(("hint provided does not correspond to an existing index",))})
    for hint in ({"bad": 1, "hint": 1}, "BAD HINT"):
        s.issue("hint_error", {"distinct": s.table, "key": "a", "query": query, "hint": hint}, error, error=True)
    s.read("a", query, Bag([1]))
    return s.finish()


def histories(rows, *, driver):
    for row in rows:
        for view in (False, True):
            yield trial(row, driver, view)
    yield multikey(driver)
    yield hints(driver)
