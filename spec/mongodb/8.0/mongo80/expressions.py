"""Pure aggregation expressions. An absent path is distinct from BSON null."""

from enum import Enum

from . import bitwise, numeric, object_expressions as objects, reductions, selections, set_expressions as sets
from . import calendar, conversions, date_forms, date_math, patterns, text_transform, text_units
from .predicate import equals
from . import angles, quantiles
from .query import fields, simple
from .bson_types import comparison_key
from .terms import Bag, BsonLimit, Decimal128, Kind, Long, Millis, Regex, require


class Missing(Enum):
    VALUE = 1


MISSING = Missing.VALUE


class ExpressionFailure(ValueError):
    """A documented command error, separate from an unmodeled expression."""

    def __init__(self, rule, code=None):
        super().__init__(rule)
        self.code = code


def path(current, parts):
    for part in parts:
        simple(part)
        require(type(current) is not list, "field paths through arrays")
        if type(current) is not dict or part not in current:
            return MISSING
        current = current[part]
    require(type(current) is not Bag, "downstream use of unordered arrays")
    return current


def user_name(name):
    simple(name)
    require(name.isascii() and name[0].islower()
            and all(c.isalnum() or c == "_" for c in name), "ASCII user variable")
    return name


def bindings(spec, row, rules, scope):
    require(type(spec) is dict, "variable document")
    result = dict(scope)
    for name, expr in spec.items():
        result[user_name(name)] = value(expr, row, rules, scope)
    return result


def compare(name, left, right):
    if name in ("$eq", "$ne"):
        return equals(left, right) == (name == "$eq")
    require(type(left) is not list and type(right) is not list, "scalar comparison operands")
    left, right = comparison_key(left), comparison_key(right)
    return {"$gt": left > right, "$gte": left >= right,
            "$lt": left < right, "$lte": left <= right,
            "$cmp": (left > right) - (left < right)}[name]


def truth(condition):
    require(type(condition) is bool, "boolean predicate required")
    return condition


def value(expr, row, rules, scope=None):
    if scope is None:
        scope = {}

    def evaluate(expression):
        return value(expression, row, rules, scope)

    if type(expr) is str and expr.startswith("$$"):
        rules.add("expr.variables")
        name, *parts = expr[2:].split(".")
        if name == "REMOVE":
            require(not parts, "REMOVE has no fields")
            return MISSING
        if name in ("ROOT", "CURRENT"):
            require(row is not None, "command expression cannot depend on a row")
            return path(scope.get("ROOT", row) if name == "ROOT" else row, parts)
        require(name in scope, "unbound variable")
        return path(scope[name], parts)
    if type(expr) is str and expr.startswith("$"):
        require(row is not None, "command expression cannot depend on a row")
        rules.add("expr.path")
        return path(row, expr[1:].split("."))
    if type(expr) is list:
        return [None if v is MISSING else v for v in map(evaluate, expr)]
    if type(expr) is not dict:
        require(expr is None or type(expr) in (int, str, bool, Long, float, Decimal128, Millis, Regex, BsonLimit),
                "literal or field path")
        return expr
    if not any(k.startswith("$") for k in expr):
        return {simple(k): item for k, e in expr.items() if (item := evaluate(e)) is not MISSING}
    require(len(expr) == 1, "one expression per operator document")
    name, arg = next(iter(expr.items()))
    if name in ("$eq", "$ne", "$lt", "$lte", "$gt", "$gte", "$cmp"):
        require(type(arg) is list and len(arg) == 2, "two comparison arguments")
        rules.add("expr.compare")
        return compare(name, *map(evaluate, arg))
    rules.add("expr." + name[1:].lower())
    if name == "$function":
        from .scripting import function
        return function(arg, evaluate)
    if name == "$toHashedIndexKey":
        require(evaluate(arg) == "string to hash", "only the published string has a known exact index key")
        return Long(763543691661428748)
    if name in angles.OPS:
        return angles.calculate(name, arg, evaluate)
    if (name == "$round" and type(arg) is list and len(arg) == 2 and type(arg[0]) is dict
            and len(arg[0]) == 1 and next(iter(arg[0])) in angles.OPS):
        return angles.rounded(arg, evaluate, rules)
    if name in text_units.OPS:
        return text_units.calculate(name, arg, evaluate, rules)
    if name in text_transform.OPS:
        return text_transform.calculate(name, arg, evaluate, rules)
    if name in patterns.OPS:
        return patterns.calculate(name, arg, evaluate, rules)
    if name in conversions.OPS:
        return conversions.calculate(name, arg, evaluate, rules)
    if name in calendar.OPS:
        return calendar.calculate(name, arg, evaluate, rules)
    if name in date_forms.OPS:
        return date_forms.calculate(name, arg, evaluate, rules)
    if name in date_math.OPS:
        return date_math.calculate(name, arg, evaluate, rules)
    if name in reductions.REDUCTIONS:
        return reductions.expression(name, arg, evaluate)
    if name in quantiles.OPS:
        ps = quantiles.probabilities(name, arg)
        return quantiles.calculate(name, ps, evaluate(arg["input"]))
    if name in bitwise.OPERATIONS:
        return bitwise.calculate(name, arg, evaluate, rules)
    if name in selections.ENDS | selections.SLICES | selections.EXTREMA:
        return selections.array(name, arg, evaluate, rules)
    if name in numeric.UNARY or name in numeric.VARIADIC or name in numeric.ROUND or name in numeric.BINARY:
        return numeric.calculate(name, arg, evaluate, rules)
    if name in objects.UNARY or name in objects.ACCESS or name == "$mergeObjects":
        return objects.object_value(name, arg, evaluate, rules)
    if name in sets.SETS or name in sets.LOGIC:
        require(type(arg) is list, "array of set or boolean expressions")
        operands = [evaluate(part) for part in arg]
        return sets.combine(name, operands) if name in sets.SETS else sets.logical(name, operands)
    if name == "$literal":
        return arg
    if name == "$rand":
        fields(arg, [])
        return Kind.UNIT_DOUBLE
    if name == "$let":
        fields(arg, ["vars", "in"])
        return value(arg["in"], row, rules, bindings(arg["vars"], row, rules, scope))
    if name == "$ifNull":
        require(type(arg) is list and len(arg) >= 2, "a fallback is required")
        for candidate in arg[:-1]:
            item = evaluate(candidate)
            if item is not MISSING and item is not None:
                return item
        return evaluate(arg[-1])
    if name == "$cond":
        if type(arg) is dict:
            fields(arg, ["if", "then", "else"])
            arg = [arg["if"], arg["then"], arg["else"]]
        require(type(arg) is list and len(arg) == 3, "three conditional arguments")
        return evaluate(arg[1] if truth(evaluate(arg[0])) else arg[2])
    if name == "$switch":
        fields(arg, ["branches", "default"])
        require(type(arg["branches"]) is list and arg["branches"], "nonempty branches")
        for branch in arg["branches"]:
            fields(branch, ["case", "then"])
            if truth(evaluate(branch["case"])):
                return evaluate(branch["then"])
        return evaluate(arg["default"])
    from .array_expressions import array_value
    return array_value(name, arg, row, rules, scope)
