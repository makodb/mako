"""Public array-filter grammar, item errors and findAndModify command errors."""

from dataclasses import dataclass

from .operator_trials import Subject, population, reject
from .terms import Number, require
from .update_constraints import change, item_failure, statement


NAMED = "$[<identifier>]"
ROW = {"_id": 1, "a": [0, 1, 0], "b": [1], "old": 5}
OK = change("$set", "a.$[i]", 2, arrayFilters=[{"i": 1}])


@dataclass(frozen=True)
class Invalid:
    label: str
    rule: str
    code: int | tuple
    bad: dict
    good: dict | None = None
    operator: str = NAMED
    role: str = "update"


def failures():
    def set_i(filters):
        return change("$set", "a.$[i]", 6, arrayFilters=filters)

    for name, bad in (("outer", {"i": 0}), ("element", ["bad"])):
        yield Invalid(name, "filter_shape", 14, set_i(bad))
    for name, bad in (("distinct", [{"i": 0, "j": 2}]), ("unused", [{"i": 0}, {"j": 1}]),
                      ("repeated", [{"i": 0}, {"i": 1}]), ("no_name", [{"$alwaysTrue": 1}])):
        yield Invalid(name, "filter_binding", 9, set_i(bad))
    yield Invalid("missing", "filter_required", 2, change("$set", "a.$[i]", 5))
    yield Invalid("empty", "filter_required", 2, set_i([]))
    for label, key in (("start_upper", "I"), ("punctuation", "i_1"), ("dollar", "$i")):
        bad = change("$set", "a.$[" + key + "]", 5, arrayFilters=[{key: 0}])
        yield Invalid(label, "filter_spelling", 2, bad, operator="$set")
    yield Invalid("text", "filter_predicate", 2, set_i([{"$text": {"$search": "foo"}}]))
    yield Invalid("script", "filter_predicate", 2, set_i([{"$where": "this.a == 2"}]))
    yield Invalid("expr", "filter_expression", 224, set_i([{"$expr": {"$eq": ["$a", "$b"]}}]))
    yield Invalid("near", "filter_near", (2, 5626500), set_i([{"i": {"$geoNear": [50, 50]}}]))
    for name, path in (("first", "a.$"), ("index", "a.0"), ("field", "a.b")):
        bad = statement({"$set": {"a.$[i]": 7, path: 6}}, arrayFilters=[{"i": 0}])
        yield Invalid("mixed_" + name, "filter_mixed", 40, bad)
    control = change("$rename", "old", "other")
    for label, bad in (("named", change("$rename", "a.$[i]", "v", arrayFilters=[{"i": 0}])),
                       ("all", change("$rename", "a.$[]", "v")), ("target", change("$rename", "a", "b.$[]"))):
        yield Invalid("dynamic_" + label, "filter_rename", 2, bad, control, "$rename")
    for marker, token, extra in (("i", NAMED, {"arrayFilters": [{"i": 0}]}), ("", "$[]", {})):
        path = "a.$[" + marker + "]"
        good = change("$set", path, 4, query={"_id": 2, "a": [0, 1]}, upsert=True, **extra)
        bad = change("$set", path, 4, query={"_id": 3}, upsert=True, **extra)
        yield Invalid("insert", "filter_equality", 2, bad, good, token)
    control = statement([{"$set": {"n": 9}}])
    invalid = statement([{"$set": {"n": 8}}], arrayFilters=[{"i": 0}])
    yield Invalid("array_filter", "filter_pipeline", 9, invalid, control, "$set", "pipeline")


def command(collection, op, atomic):
    if not atomic:
        return {"update": collection, "updates": [op]}
    extra = {k: v for k, v in op.items() if k not in ("q", "u")}
    return {"findAndModify": collection, "query": op["q"], "update": op["u"], "new": True, **extra}


def cases(*, driver):
    for case in failures():
        for atomic in (False, True):
            label = ("atomic_" if atomic else "statement_") + case.label
            target = Subject(case.role, case.operator, label)
            m = population(target, [ROW], driver=driver)
            m.issue(command(m.collection, case.good or OK, atomic))
            reply = m.steps[-1].expect.fields
            require(reply["ok"] == Number(1) and "writeErrors" not in reply, "valid array-filter control")
            cmd = {**command(m.collection, case.bad, atomic), "$db": m.database}
            rule = "limits." + case.rule
            if atomic or case.rule == "filter_shape":
                invalid = None
                if case.label == "outer":
                    invalid = "arrayFilters" if atomic else "updates[].arrayFilters"
                yield reject(m, target, cmd, (rule, "limits.filter_command"), case.code, invalid_type=invalid)
            else:
                yield item_failure(m, target, cmd, rule, case.code)
