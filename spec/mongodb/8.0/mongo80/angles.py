"""Direct anchors and explicitly rounded trigonometric observations."""

import math

from .predicate import NUMBERS
from .terms import require


OPS = {"$acos": math.acos, "$acosh": math.acosh, "$asin": math.asin, "$asinh": math.asinh,
       "$atan": math.atan, "$atanh": math.atanh, "$atan2": math.atan2, "$cos": math.cos,
       "$cosh": math.cosh, "$sin": math.sin, "$sinh": math.sinh, "$tan": math.tan,
       "$tanh": math.tanh, "$degreesToRadians": math.radians, "$radiansToDegrees": math.degrees}


def calculate(name, arg, evaluate, places=None):
    from .expressions import ExpressionFailure, MISSING

    items = arg if type(arg) is list else [arg]
    require(len(items) == (2 if name == "$atan2" else 1), "angle operator arity")
    args = [evaluate(item) for item in items]
    if any(a is None or a is MISSING for a in args):
        return None
    if not all(type(a) in NUMBERS for a in args):
        raise ExpressionFailure("angle.type")
    if any(math.isnan(x) for x in args):
        return math.nan
    x = args[0]
    if name in ("$acos", "$asin", "$atanh") and abs(x) > 1:
        raise ExpressionFailure("angle.interval")
    if name == "$acosh" and x < 1:
        raise ExpressionFailure("angle.acosh")
    if name in ("$sin", "$cos", "$tan") and math.isinf(x):
        raise ExpressionFailure("angle.infinite")
    if name == "$atanh" and abs(x) == 1:
        return math.copysign(math.inf, x)
    if any(math.isinf(a) for a in args):
        require(name not in ("$atan", "$atan2"), "undocumented infinite inverse tangent")
        return OPS[name](*args)
    if name == "$atan2":
        require(args[1] != 0, "nonzero horizontal component")
    if places is None:
        require(x == (1 if name in ("$acos", "$acosh") else 0)
                and (name != "$atan2" or args[1] > 0), "direct exact angle anchor")
        return 1.0 if name in ("$cos", "$cosh") else 0.0
    require(type(places) is int and 0 <= places <= 5, "explicit short decimal rounding")
    require(all(abs(a) <= (360 if name == "$degreesToRadians" else 6) for a in args),
            "bounded inputs for rounded angle")
    result = OPS[name](*args)
    scaled = abs(result) * 10**places
    # No epsilon is applied to the observed BSON double. Keep generated
    # obligations well away from ties and singularities in the first place.
    require(abs(result) <= 1000 and abs(scaled % 1 - 0.5) >= 0.001, "rounding boundary")
    return round(result, places)


def rounded(arg, evaluate, rules):
    expr, digits = arg
    name, operand = next(iter(expr.items()))
    rules.update(("angle.rounded", "expr." + name[1:].lower()))
    return calculate(name, operand, evaluate, evaluate(digits))
