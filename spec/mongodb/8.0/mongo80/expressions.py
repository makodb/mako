"""Pure aggregation expressions. An absent path is distinct from BSON null."""

from enum import Enum

from . import bitwise, numeric, object_expressions as objects, reductions, selections, set_expressions as sets
from . import calendar, conversions, date_forms, date_math, patterns, text_transform, text_units
from .paths import extract
from . import angles, collated_values, hash_values, quantiles
from .query import fields, simple
from .bson_types import comparison_key
from .terms import Bag, BsonLimit, Decimal128, Kind, Long, Millis, Regex, Undefined, require


class Missing(Enum):
    VALUE = 1


MISSING = Missing.VALUE


class ExpressionFailure(ValueError):
    """A documented command error, separate from an unmodeled expression."""

    def __init__(self, rule, code=None):
        super().__init__(rule)
        self.code = code


def path(current, parts):
    return extract(current, [simple(part) for part in parts], MISSING)


def user_name(name):
    simple(name)
    require(name.isascii() and name[0].islower()
            and all(c.isalnum() or c == "_" for c in name), "ASCII user variable")
    return name


def bindings(spec, row, rules, scope, *, mode=None):
    require(type(spec) is dict, "variable document")
    result = dict(scope)
    for name, expr in spec.items():
        result[user_name(name)] = value(expr, row, rules, scope, mode=mode)
    return result


def compare(name, left, right):
    # Aggregation compares complete operands. Its missing sentinel has
    # the same rank as Undefined, even though $type distinguishes them.
    a, b = (comparison_key(Undefined() if v is MISSING else v) for v in (left, right))
    if name in ("$eq", "$ne"):
        return (a == b) == (name == "$eq")
    order = (a > b) - (a < b)
    return {"$gt": order > 0, "$gte": order >= 0, "$lt": order < 0,
            "$lte": order <= 0, "$cmp": order}[name]


truth = sets.boolean


def selector(rules, rule, scope=None):
    """Compile a top-level $expr using the same bindings in each logical branch."""
    def compile_expression(expr):
        rules.add(rule)
        return lambda row: truth(value(expr, row, rules, scope))

    return compile_expression


def value(expr, row, rules, scope=None, *, mode=None):
    if scope is None:
        scope = {}

    def evaluate(expression):
        return value(expression, row, rules, scope, mode=mode)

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
    if mode:
        require(name in collated_values.ALLOWED, "unmodeled operator in collated evaluation")
        if name in collated_values.TEXT:
            rules.add("collation.literal_text")
        if name in collated_values.SCOPE:
            rules.add("collation.nested")
    if name in collated_values.COMPARE:
        require(type(arg) is list and len(arg) == 2, "two comparison arguments")
        rules.add("expr.compare")
        left, right = map(evaluate, arg)
        if mode:
            require(all(v is MISSING or v is None or type(v) in (bool, int, str) for v in (left, right)),
                    "scalar collated comparison")
            if type(left) is str and type(right) is str:
                left, right = collated_values.pair(name, left, right, mode, rules)
        return compare(name, left, right)
    rules.add("expr." + name[1:].lower())
    if name == "$function":
        from .scripting import function
        return function(arg, evaluate)
    if name == "$toHashedIndexKey":
        return hash_values.key(evaluate(arg))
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
        ps = quantiles.probabilities(name, arg, rules, scope)
        return quantiles.calculate(name, ps, evaluate(arg["input"]), rules=rules)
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
        if mode and name in sets.SETS:
            return collated_values.combine(name, operands, mode, rules)
        return sets.combine(name, operands) if name in sets.SETS else sets.logical(name, operands)
    if name == "$literal":
        return arg
    if name == "$rand":
        fields(arg, [])
        return Kind.UNIT_DOUBLE
    if name == "$let":
        fields(arg, ["vars", "in"])
        nested = bindings(arg["vars"], row, rules, scope, mode=mode)
        return value(arg["in"], row, rules, nested, mode=mode)
    if name == "$ifNull":
        require(type(arg) is list and len(arg) >= 2, "a fallback is required")
        for candidate in arg[:-1]:
            item = evaluate(candidate)
            if item is not MISSING and item is not None and type(item) is not Undefined:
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
    return array_value(name, arg, row, rules, scope, mode=mode)
