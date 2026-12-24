"""Expression documents, operand lists and domain restrictions on the same input."""

from .array_cases import project
from .hash_values import key
from .model import Model
from .operator_trials import WIRE, Rejection, Subject, aggregate, failure
from .placement import cursor
from .terms import Bind, Kind, Millis, Ref, Step


ROW = {"_id": 1, "a": 2, "b": 4, "x": [1, 2], "y": [2, 3], "s": "Ab",
       "pairs": [["k", 3]], "obj": {"k": 3}, "when": Millis(0)}
ARGS = (16020, 5066300, 7158200)
SET_CODES = (5126900, 7158100)


def shape():
    # These expressions accept an arbitrary operand or a variable-length
    # argument list. The negative case is the expression document grammar,
    # not a restriction on the values of a legal operand list.
    for name, arg in (
            ("$and", [True, "$a"]), ("$or", [False, "$b"]), ("$literal", "$a"),
            ("$avg", "$x"), ("$max", "$x"), ("$min", "$x"), ("$sum", "$x"),
            ("$stdDevPop", "$x"), ("$stdDevSamp", ["$b", "$b"])):
        valid = {name: arg}
        yield name, "sibling", valid, {**valid, "extra": 1}, "limits.expression", None


def arities():
    for name in ("$cmp", "$eq", "$gt", "$gte", "$lt", "$lte", "$ne"):
        yield name, ["$a", "$b"], None
    for name in ("$isArray", "$isNumber", "$type", "$toBool", "$toString"):
        yield name, ["$_id"], None
    for name in ("$toLower", "$toUpper"):
        yield name, ["$s"], (16020, 16007, 14, 5066300, 7158200)
    for name in ("$allElementsTrue", "$anyElementTrue", "$not"):
        yield name, ["$x"], None
    yield "$arrayElemAt", ["$x", 0], ARGS
    yield "$strcasecmp", ["$s", "ab"], None
    yield "$in", ["$a", "$x"], ARGS


def lists():
    for name, args, code in arities():
        # The calculator accepts the single-argument abbreviation. Keep
        # array syntax for operators whose argument is itself an array.
        arg = args if len(args) != 1 or name in ("$allElementsTrue", "$anyElementTrue", "$not") else args[0]
        for label, bad in (("short", args[:-1]), ("long", [*args, args[0]])):
            yield name, label, {name: arg}, {name: bad}, "limits.arity", code
    yield "$ifNull", "short", {"$ifNull": ["$a", 0]}, {"$ifNull": ["$a"]}, "limits.minimum", None


def operands():
    for name, code in (("$setUnion", (17043,)), ("$setIntersection", (17047,)),
                       ("$setDifference", (17048, 17049)), ("$setEquals", (17044,)),
                       ("$setIsSubset", (17042, 17046))):
        for position, invalid in (("left", ["$s", "$y"]), ("right", ["$x", "$s"])):
            yield name, position, ["$x", "$y"], invalid, "limits.set", (*code, *SET_CODES)
    for name in ("$first", "$last"):
        yield name, "scalar", "$x", "$a", "limits.elements", None
    yield "$allElementsTrue", "scalar", ["$x"], ["$a"], "limits.elements", None
    yield "$anyElementTrue", "scalar", ["$x"], ["$a"], "limits.elements", (17041, 5159200, 7158300)
    yield "$concatArrays", "scalar", ["$x", "$y"], ["$x", "$a"], "limits.elements", (28664, 5153400, 7158000)
    yield "$concat", "numeric", ["$s", "c"], ["$s", "$a"], "limits.concat", None
    yield "$arrayToObject", "string", "$pairs", "$s", "limits.object", (40386, 5153200)
    yield "$objectToArray", "array", "$obj", "$x", "limits.object", (40390, 5153215)
    yield "$mergeObjects", "scalar", ["$obj", "$obj"], ["$obj", "$a"], "limits.object", (40400, 5911200)
    yield "$exp", "string", 0, "string", "limits.log", 28765
    yield "$log", "base_zero", [100, 10], [100, 0], "limits.log", 28759
    yield "$log", "zero", [100, 10], [0, 10], "limits.log", 28758
    yield "$ln", "zero", 1, 0, "limits.log", (28766, 4903706, 7157706)
    yield "$log10", "zero", 100, 0, "limits.log", (28761, 4903708, 7157708)


def documents():
    yield "$rand", "field", {}, {"seed": 1}, "limits.rand", None
    let = {"vars": {"low": 1}, "in": "$$low"}
    yield "$let", "missing_in", let, {"vars": {"low": 1}}, "limits.let", None
    yield "$let", "binding", let, {"vars": {"low": 1, "high": "$$low"}, "in": "$$high"}, "limits.let", None
    access = {"field": "k", "input": "$obj"}
    for label, bad, code in (("no_field", {"input": "$obj"}, 3041702), ("no_input", {"field": "k"}, 3041703),
                             ("extra", {**access, "unknown": True}, 3041701)):
        yield "$getField", label, access, bad, "limits.getfield", code

    choice = {"branches": [{"case": True, "then": "$a"}], "default": 0}
    for label, branches, code in (("nonarray", True, 40061), ("scalar", [1], 40062),
                                  ("case", [{"then": 1}], 40064), ("then", [{"case": True}], 40065),
                                  ("field", [{"case": True, "then": 1, "x": True}], 40063), ("empty", [], 40068)):
        yield "$switch", label, choice, {**choice, "branches": branches}, "limits.switch", code

    diff = {"startDate": "$when", "endDate": "$when", "unit": "hour"}
    yield ("$dateDiff", "start", diff, {**diff, "startDate": "$s"}, "limits.dates",
           (5166307, 5166500, 5166501, 7157921, 7157922))
    yield ("$dateToParts", "date", {"date": "$when", "timezone": "UTC"}, {"timezone": "UTC"},
           "limits.dates", (40522, 4997700, 7157911))
    render = {"date": "$when", "format": "%Y-%m-%d"}
    yield "$dateToString", "format", render, {**render, "format": 5}, "limits.dates", (18533, 4997902, 4997903)


def specifications():
    yield from shape()
    yield from lists()
    for family in (operands, documents):
        for name, label, arg, bad, rule, code in family():
            yield name, label, {name: arg}, {name: bad}, rule, code


def array_key(*, driver):
    # This operand is an expression in its own right. The published key
    # vectors cover [] and three strings. For other arrays compare the
    # direct expression to a literal with the same evaluated elements.
    name = "$toHashedIndexKey"
    target = Subject("expression", name, "sibling")
    m = Model(target.name, ("c_" if driver else "w_") + target.name)
    words = ["bar", "baz", "qux"]
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "start": words[0], "words": words}]})
    fields = {"empty": {name: []}, "words": {name: "$words"},
              "computed": {name: ["$start", "baz", "qux"]}, "literal": {name: {"$literal": [1, 1]}},
              "pair": {name: ["$_id", "$_id"]}}
    row = {"_id": 1, "empty": key([]), "words": key(words), "computed": key(words),
           "literal": Bind("pairKey", Kind.INT64), "pair": Ref("pairKey", Kind.INT64)}
    cmd = {"aggregate": m.collection, "pipeline": project(**fields), "cursor": {}, "$db": m.database}
    rules = (*WIRE, "limits.hash_array", "expr.literal", "expr.tohashedindexkey")
    m.steps.append(Step(rules, cmd, cursor([row], m.database + "." + m.collection)))
    bad = {**fields, "pair": {**fields["pair"], "extra": 1}}
    invalid = {**cmd, "pipeline": project(**bad)}
    m.steps.append(Rejection((*WIRE, "limits.expression"), invalid, failure(None), subject=target))
    m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})
    return m.finish()


def cases(*, driver):
    yield array_key(driver=driver)
    for name, label, valid, invalid, rule, code in specifications():
        target = Subject("expression", name, label)
        yield aggregate(target, [ROW], project(result=valid), project(result=invalid), rule, code, driver=driver)
