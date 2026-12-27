"""Accumulator grammar in a group with one computed output."""

from . import scripting_cases
from .decimal128 import parse
from .operator_trials import Subject, aggregate


ROWS = ({"_id": 1, "a": 2, "b": 4, "doc": {"x": 1}},
        {"_id": 2, "a": 6, "b": 4, "doc": {"x": 2, "y": 1}})
ORDER = {"_id": 1}


def stages(operator, argument):
    return [{"$sort": ORDER}, {"$group": {"_id": None, "result": {operator: argument}}}]


def unary():
    # A direct argument list is invalid, even for operators whose
    # expression form accepts multiple operands.
    for name in ("$addToSet", "$avg", "$first", "$last", "$max", "$mergeObjects",
                 "$min", "$push", "$stdDevPop", "$stdDevSamp", "$sum"):
        arg = "$doc" if name == "$mergeObjects" else "$b" if name == "$stdDevSamp" else "$a"
        for label, bad in (("empty", []), ("singleton", [arg]), ("two", [arg, arg])):
            yield name, label, arg, bad, "limits.unary", None
    yield "$push", "array_value", {"$literal": [4, 5, 6]}, [4, 5, 6], "limits.unary", None
    yield "$count", "fields", {}, {"input": "$a"}, "limits.count", None
    yield "$count", "scalar", {}, 1, "limits.count", None
    yield "$mergeObjects", "scalar", "$doc", "$a", "limits.documents", None


def counts():
    for name in ("$minN", "$maxN", "$firstN", "$lastN", "$topN", "$bottomN", "$top", "$bottom"):
        ranked = name in ("$topN", "$bottomN", "$top", "$bottom")
        arg = {"sortBy": ORDER, "output": "$a"} if ranked else {"input": "$a"}
        if name.endswith("N"):
            arg["n"] = 2
            failures = [("string", "two", 5787902), ("fraction", 3.2, 5787903),
                        ("negative", -1, 5787908), ("zero", 0, 5787908)]
            if not ranked:
                failures.append(("overflow", parse("9223372036854775808"), 5787903))
            for label, n, classic in failures:
                # The release tests import the alternative error list.
                yield name, label, arg, {**arg, "n": n}, "limits.group_n", (classic, 7548606)
        else:
            yield name, "unexpected_n", arg, {**arg, "n": 2}, "limits.group_rank", 5788002

        for key in arg:
            code = {"n": 5788003 if ranked else 5787906, "input": 5787907,
                    "sortBy": 5788005, "output": 5788004}[key]
            bad = {k: v for k, v in arg.items() if k != key}
            yield name, "no_" + key, arg, bad, "limits.group_fields", code
        yield name, "unknown", arg, {**arg, "extra": 1}, "limits.group_fields", 5788002 if ranked else 5787901
        if ranked:
            for label, sort, code in (("string_order", "a", 10065), ("bad_direction", {"a": 2}, 15975),
                                      ("text_direction", {"a": "bad"}, 15974)):
                yield name, label, arg, {**arg, "sortBy": sort}, "limits.group_rank", code


def quantiles():
    for name in ("$median", "$percentile"):
        arg = {"method": "approximate", "input": "$b"}
        if name == "$percentile":
            arg["p"] = [0.5]
            for label, p in (("empty", []), ("scalar", 0.5), ("large", [0.5, 10]), ("mixed", [0.5, "x"])):
                yield name, label, arg, {**arg, "p": p}, "limits.group_quantile", None
        else:
            yield name, "probability", arg, {**arg, "p": [0.5]}, "limits.group_quantile", None
        for key in arg:
            bad = {k: v for k, v in arg.items() if k != key}
            yield name, "no_" + key, arg, bad, "limits.group_quantile", None
        for label in ("continuous", "discrete", "unregistered"):
            yield name, label, arg, {**arg, "method": label}, "limits.group_quantile", None
        yield name, "unknown", arg, {**arg, "extra": 42}, "limits.group_quantile", None


def cases(*, driver):
    for family in (unary, counts, quantiles):
        for name, label, valid, invalid, rule, code in family():
            yield aggregate(Subject("group", name, label), list(ROWS), stages(name, valid),
                            stages(name, invalid), rule, code, driver=driver)
    arg = scripting_cases.mean()["$accumulator"]
    for key, code in (("initArgs", 4544711), ("accumulateArgs", 4544712)):
        yield aggregate(Subject("group", "$accumulator", key), scripting_cases.ratings(),
                        stages("$accumulator", arg), stages("$accumulator", {**arg, key: {"$const": 5}}),
                        "limits.group_script", code, driver=driver)
