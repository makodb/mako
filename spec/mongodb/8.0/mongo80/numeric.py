"""Finite arithmetic with explicit BSON widths and exactly representable examples."""

from math import ceil, floor, isfinite, isqrt, prod

from .predicate import NUMBERS
from .terms import Long, Millis, require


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


def date_math(name, args):
    dates = [item.value for item in args if type(item) is Millis]
    offsets = [item for item in args if type(item) is not Millis]
    require(all(type(v) in (int, Long) for v in offsets), "integral millisecond offsets")
    if name == "$subtract" and len(dates) == 2:
        delta = dates[0] - dates[1]
        require(-(2**63) <= delta < 2**63, "bounded date difference")
        return Long(delta)
    require(len(dates) == 1 and (name == "$add" or name == "$subtract" and type(args[0]) is Millis),
            "one date and millisecond offsets")
    result = dates[0] + (sum(offsets) if name == "$add" else -offsets[0])
    require(-(2**63) <= result < 2**63, "bounded date result")
    return Millis(result)


def rounded(name, n, place):
    from .expressions import ExpressionFailure

    if type(n) not in NUMBERS:
        raise ExpressionFailure("numeric.operand")
    require(type(place) in (int, Long), "integer precision")
    if not -20 <= place <= 100:
        raise ExpressionFailure("numeric.outside", 51083)
    require(abs(n) < 2**50
            and int(n * 8) == n * 8, "integers or exact eighths")
    # Scale an exact fraction, truncate the magnitude, then break half
    # ties by the parity of the retained digit. Truncation never rounds.
    top, bottom = abs(n).as_integer_ratio()
    top *= 10 ** max(0, place)
    bottom *= 10 ** max(0, -place)
    q, r = divmod(top, bottom)
    if name == "$round" and (r * 2 > bottom or r * 2 == bottom and q % 2):
        q += 1
    q = -q if n < 0 else q
    if place > 0:
        q = q / (10 ** place) if type(n) is float else q // (10 ** place)
    else:
        q *= 10 ** -place
    require(type(n) is float or type(n) is Long or -(2**31) <= q < 2**31, "rounding overflow")
    return type(n)(q)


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
    require((name in UNARY and len(exprs) == 1) or (name in ROUND and 1 <= len(exprs) <= 2)
            or (name in BINARY and len(exprs) == 2) or (name in VARIADIC and len(exprs) >= 2),
            "modeled arithmetic arity")
    args = [evaluate(expr) for expr in exprs]
    if any(v is MISSING or v is None for v in args):
        require(name in UNARY | ROUND | {"$pow", "$log"}, "unmodeled null arithmetic")
        return None
    if any(type(v) is Millis for v in args):
        return date_math(name, args)
    x = args[0]
    if name in ROUND:
        if len(args) == 2 and args[1] in (-19, 99):
            rules.add("numeric.inside")
        if len(args) == 2 and args[1] in (-20, 100):
            rules.add("numeric.endpoints")
        return rounded(name, x, args[1] if len(args) == 2 else 0)
    require(all(type(v) in NUMBERS and isfinite(v) for v in args), "finite arithmetic operands")
    if any(type(v) is float for v in args):
        require(all(abs(v) < 2**26 and int(v * 8) == v * 8 for v in args), "bounded binary inputs")
    if name == "$add":
        return promote(sum(args), args)
    if name == "$multiply":
        return promote(prod(args), args)
    if name == "$abs":
        return promote(abs(x), args)
    if name in ("$floor", "$ceil"):
        return promote((floor if name == "$floor" else ceil)(x), args)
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
    if name == "$subtract":
        return promote(x - y, args)
    if name == "$divide":
        require(y and type(y) in (int, Long) and not (abs(y) & (abs(y) - 1)), "power-of-two divisor")
        return x / y
    if name == "$mod":
        require(y != 0, "nonzero modulus")
        result = abs(x) % abs(y)
        return promote(-result if x < 0 else result, args)
    if name == "$pow":
        if x == 0 and y < 0:
            raise ExpressionFailure("numeric.power")
        require(type(y) is int and 0 <= y <= 10 and abs(x) <= 1000, "bounded nonnegative exponent")
        return promote(x ** y, args)
    require(name == "$log", "logarithm")
    return exact_log(x, y)
