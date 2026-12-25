"""Aggregation arithmetic, rounding, powers and exact transcendental anchors."""

from decimal import Decimal, ROUND_CEILING, ROUND_DOWN, ROUND_FLOOR
from math import ceil, copysign, floor, fmod, isfinite, isnan, isqrt

from . import arithmetic
from .predicate import NUMBERS
from .terms import Decimal128, Long, require


ROUND = {"$round", "$trunc"}
UNARY = {"$abs", "$ceil", "$floor", "$sqrt", "$log10", "$ln", "$exp"}
BINARY = {"$subtract", "$divide", "$mod", "$pow", "$log"}
VARIADIC = {"$add", "$multiply"}


def promote(result, args):
    require(isfinite(result), "finite numeric result")
    if any(type(v) is float for v in args) or not -(2**63) <= result < 2**63:
        return float(result)
    if any(type(v) is Long for v in args) or not -(2**31) <= result < 2**31:
        return Long(result)
    return int(result)


def precision(value):
    """Accept a whole number in any BSON numeric width in the release range."""
    from .expressions import ExpressionFailure

    if type(value) not in arithmetic.TYPES:
        raise ExpressionFailure("places.kind", (16004, 5155301))
    if type(value) is float and isnan(value):
        raise ExpressionFailure("places.nan", (31109, 5155301))
    n = Decimal.from_float(value) if type(value) is float else arithmetic.decimal(value)
    if not n.is_finite() or n != n.to_integral_value(context=arithmetic.context()):
        raise ExpressionFailure("places.fraction", (51082, 5155301))
    if not -20 <= n <= 100:
        raise ExpressionFailure("numeric.outside", 51083)
    return int(n)


def rounded(name, n, place, rules=None):
    from .expressions import ExpressionFailure

    if type(n) not in arithmetic.TYPES:
        raise ExpressionFailure("numeric.operand", (51081, 5155300))
    place = precision(place)
    if rules is not None:
        if place in (-19, 99):
            rules.add("numeric.inside")
        if place in (-20, 100):
            rules.add("numeric.endpoints")
    if type(n) is Decimal128:
        operand = arithmetic.decimal(n)
        if not operand.is_finite():
            return n
        # Do not manufacture more than 34 coefficient digits when
        # extending the fractional part of a finite decimal.
        scale = -place if operand.is_zero() else max(-place, operand.adjusted() - 33)
        context = arithmetic.context()
        if name == "$trunc":
            context.rounding = ROUND_DOWN
        result = context.quantize(operand, Decimal((0, (1,), scale)))
        require(result.is_finite(), "representable decimal quantization")
        return arithmetic.encode(result)
    if type(n) is float and not isfinite(n):
        return n
    # Apply the requested place to the exact stored binary fraction.
    top, bottom = abs(n).as_integer_ratio()
    top *= 10 ** max(0, place)
    bottom *= 10 ** max(0, -place)
    q, r = divmod(top, bottom)
    if name == "$round" and (r * 2 > bottom or r * 2 == bottom and q % 2):
        q += 1
    q *= 10 ** max(0, -place)
    divisor = 10 ** max(0, place)
    if type(n) is float:
        return copysign(q / divisor, n)
    result = (-q if n < 0 else q) // divisor
    if not -(2**63) <= result < 2**63:
        raise ExpressionFailure("places.overflow", (51080, 5155302))
    return Long(result) if type(n) is Long or not -(2**31) <= result < 2**31 else result


def remainder(x, y):
    """Truncating remainder with the sign of the dividend and the widest input tag."""
    from .expressions import ExpressionFailure

    require(type(x) in arithmetic.TYPES and type(y) in arithmetic.TYPES, "numeric remainder")
    zero = arithmetic.decimal(y).is_zero() if type(y) is Decimal128 else y == 0
    if zero:
        raise ExpressionFailure("modulus.zero", (16610, 4848403))
    if Decimal128 in (type(x), type(y)):
        def operand(n):
            if type(n) is float and not isfinite(n):
                return Decimal.from_float(n)
            return arithmetic.decimal(n)

        left, right = operand(x), operand(y)
        if not left.is_finite() or right.is_nan():
            return arithmetic.encode(Decimal("NaN"))
        if right.is_infinite():
            return arithmetic.encode(left)
        result = arithmetic.context().remainder(left, right)
        require(result.is_finite(), "bounded decimal quotient")
        return arithmetic.encode(result)
    if float in (type(x), type(y)):
        if not isfinite(x) or isnan(y):
            return float("nan")
        return fmod(x, y)
    magnitude = abs(x) % abs(y)
    return promote(-magnitude if x < 0 else magnitude, (x, y))


def directed(name, x):
    """Absolute magnitude or directed rounding to an integral value."""
    from .expressions import ExpressionFailure

    if type(x) not in arithmetic.TYPES:
        raise ExpressionFailure("directed.operand", 28765)
    if type(x) is Decimal128:
        d = arithmetic.decimal(x)
        if name == "$abs":
            return arithmetic.encode(d.copy_abs())
        if not d.is_finite():
            return x
        rounding = ROUND_CEILING if name == "$ceil" else ROUND_FLOOR
        return arithmetic.encode(d.to_integral_value(rounding=rounding, context=arithmetic.context()))
    if name == "$abs":
        require(type(x) is not Long or x != -(2**63), "absolute magnitude within signed long range")
        return abs(x) if type(x) is float else promote(abs(x), [x])
    if type(x) is not float or not isfinite(x):
        return x
    result = (floor if name == "$floor" else ceil)(x)
    return copysign(float(result), x)


def exact_log(n, base):
    require(type(n) in (int, Long) and type(base) is int and base > 1 and n > 0, "positive integral logarithm")
    exponent = 0
    while n > 1:
        n, remainder = divmod(n, base)
        require(not remainder, "exact powers only")
        exponent += 1
    return float(exponent)


def calculate(name, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    exprs = arg if type(arg) is list else [arg]
    if name in ROUND and len(exprs) > 2:
        raise ExpressionFailure("places.arity", 28667)
    require((name in UNARY and len(exprs) == 1) or (name in ROUND and 1 <= len(exprs) <= 2)
            or (name in BINARY and len(exprs) == 2) or name in VARIADIC,
            "modeled arithmetic arity")
    args = [evaluate(expr) for expr in exprs]
    if name in arithmetic.OPS:
        return arithmetic.calculate(name, args, rules)
    if any(v is MISSING or v is None for v in args):
        require(name in UNARY | ROUND | {"$pow", "$log", "$mod"}, "unmodeled null arithmetic")
        return None
    x = args[0]
    if name in ROUND:
        return rounded(name, x, args[1] if len(args) == 2 else 0, rules)
    if name == "$mod":
        return remainder(*args)
    if name in ("$abs", "$ceil", "$floor"):
        return directed(name, x)
    require(all(type(v) in NUMBERS and isfinite(v) for v in args), "finite arithmetic operands")
    if any(type(v) is float for v in args):
        require(all(abs(v) < 2**26 and int(v * 8) == v * 8 for v in args), "bounded binary inputs")
    if name == "$sqrt":
        if x < 0:
            raise ExpressionFailure("numeric.sqrt")
        require(type(x) in (int, Long) and isqrt(x)**2 == x, "integer squares only")
        return float(isqrt(x))
    if name == "$log10":
        return exact_log(x, 10)
    if name in ("$ln", "$exp"):
        require(x == (1 if name == "$ln" else 0), "exact natural logarithm and exponential anchors")
        return 0.0 if name == "$ln" else 1.0
    y = args[1]
    if name == "$pow":
        if x == 0 and y < 0:
            raise ExpressionFailure("numeric.power")
        require(type(y) is int and 0 <= y <= 10 and abs(x) <= 1000, "bounded nonnegative exponent")
        return promote(x ** y, args)
    require(name == "$log", "logarithm")
    return exact_log(x, y)
