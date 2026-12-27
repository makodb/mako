"""BSON width promotion and single-round arithmetic for aggregation expressions."""

from decimal import Context, Decimal, ROUND_HALF_EVEN
from math import isfinite
from operator import add, mul, sub

from . import decimal128 as bid
from .terms import Decimal128, Long, Millis, Number, require


OPS = {"$add": add, "$subtract": sub, "$multiply": mul, "$divide": None}
TYPES = (int, Long, float, Decimal128)
TYPE_ERRORS = {"$add": 16554, "$subtract": 16556, "$multiply": 16555, "$divide": 16609}


def context():
    """Fresh IEEE decimal128 context, independent of host precision and flags."""
    return Context(prec=bid.DIGITS, Emin=-6143, Emax=6144, clamp=1, rounding=ROUND_HALF_EVEN, traps=[])


def decimal(value):
    """Exact decimal and integral inputs. The 8.0 double constructor keeps 15 significant digits."""
    if type(value) is Decimal128:
        return Decimal(bid.render(value))
    if type(value) in (int, Long):
        return Decimal(int(value))
    require(type(value) is float and isfinite(value), "finite double for decimal promotion")
    number = Decimal.from_float(value)
    if number.is_zero():
        return number
    # Rounding may move a value such as 9.999999999999998 into a new decade.
    ctx = context()
    ctx.prec = 15
    rounded = ctx.plus(number)
    unit = Decimal((0, (1,), rounded.adjusted() - 14))
    return ctx.quantize(rounded, unit)


def encode(value):
    """Preserve sign and quantum even for zero. Encode only values already rounded at the operation."""
    if value.is_nan():
        return Decimal128(bid.NAN)
    sign = bid.SIGN if value.is_signed() else 0
    if value.is_infinite():
        return Decimal128(sign | bid.INFINITY)
    _, digits, exponent = value.as_tuple()
    require(len(digits) <= bid.DIGITS and bid.MIN_EXPONENT <= exponent <= bid.MAX_EXPONENT,
            "operation did not produce a representable decimal")
    coefficient = 0
    for digit in digits:
        coefficient = 10 * coefficient + digit
    return Decimal128(sign | ((exponent + bid.BIAS) << 113) | coefficient)


def invalid(name):
    from .expressions import ExpressionFailure
    raise ExpressionFailure("arithmetic.operand", (TYPE_ERRORS[name], 14))


def pair(name, x, y, rules):
    from .expressions import ExpressionFailure

    require(name in OPS and type(x) in TYPES and type(y) in TYPES, "binary numeric operands")
    if name == "$divide" and (decimal(y).is_zero() if type(y) is Decimal128 else y == 0):
        raise ExpressionFailure("arithmetic.zero", (16608, 2))
    if Decimal128 in (type(x), type(y)):
        rules.add("arithmetic.decimal")
        if float in (type(x), type(y)):
            rules.add("arithmetic.from_double")
        ctx = context()
        fn = {"$add": ctx.add, "$multiply": ctx.multiply, "$subtract": ctx.subtract, "$divide": ctx.divide}
        return encode(fn[name](decimal(x), decimal(y)))
    if name == "$divide":
        return float(x) / float(y)
    op = OPS[name]
    if float in (type(x), type(y)):
        return op(float(x), float(y))
    result = op(x, y)
    if not -(2**63) <= result < 2**63:
        return op(float(x), float(y))
    if Long in (type(x), type(y)) or not -(2**31) <= result < 2**31:
        return Long(result)
    return result


def interval(value):
    """Round a numeric millisecond offset before combining it with a date."""
    from .expressions import ExpressionFailure

    if type(value) is Decimal128:
        d = decimal(value)
        if not d.is_finite() or d.adjusted() > 18 and not d.is_zero():
            raise ExpressionFailure("arithmetic.date_overflow", 15)
        result = int(d.to_integral_value(rounding=ROUND_HALF_EVEN, context=context()))
    elif type(value) is float:
        if not isfinite(value):
            raise ExpressionFailure("arithmetic.date_overflow", 15)
        numerator, denominator = value.as_integer_ratio()
        # Nearest millisecond, with a halfway double offset rounded away from zero.
        magnitude = (2 * abs(numerator) + denominator) // (2 * denominator)
        result = -magnitude if numerator < 0 else magnitude
    else:
        result = int(value)
    if not -(2**63) <= result < 2**63:
        raise ExpressionFailure("arithmetic.date_overflow", 15)
    return result


def combine(name, x, y, rules):
    from .expressions import ExpressionFailure

    if type(x) is not Millis and type(y) is not Millis:
        return pair(name, x, y, rules)
    if type(x) is Millis and type(y) is Millis:
        if name == "$add":
            raise ExpressionFailure("arithmetic.two_dates", 16612)
        if name != "$subtract":
            invalid(name)
        difference = x.value - y.value
        require(-(2**63) <= difference < 2**63, "bounded difference between dates")
        return Long(difference)
    if name == "$add" and type(y) is Millis:
        x, y = y, x
    if type(x) is not Millis or name not in ("$add", "$subtract"):
        invalid(name)
    if type(y) in (float, Decimal128):
        rules.add("arithmetic.date_offset")
    total = OPS[name](x.value, interval(y))
    if not -(2**63) <= total < 2**63:
        raise ExpressionFailure("arithmetic.date_overflow", 15)
    return Millis(total)


def calculate(name, args, rules):
    from .expressions import MISSING

    require(name in OPS and (len(args) == 2 or name in ("$add", "$multiply")), "arithmetic arity")
    if not args:
        rules.add("arithmetic.identity")
        return int(name == "$multiply")
    if any(x is MISSING or x is None for x in args):
        require(all(x is MISSING or x is None or type(x) in TYPES for x in args), "multiple failure conditions")
        rules.add("arithmetic.null")
        return None
    if (len(args) == 2 and name in ("$add", "$subtract") and any(type(x) is Millis for x in args)
            and any(type(x) is Number for x in args)):
        # Calendar parts have a known integer value with no promised
        # BSON width. Both integer widths give the same date displacement.
        amount, = (x for x in args if type(x) is Number)
        require(amount.integral and type(amount.value) is int and -(2**63) <= amount.value < 2**63,
                "exact integral displacement")
        args = [x.value if type(x) is Number else x for x in args]
    if any(type(x) not in (*TYPES, Millis) for x in args):
        invalid(name)
    result = args[0]
    if len(args) == 1 and type(result) is Millis and name != "$add":
        invalid(name)
    for value in args[1:]:
        result = combine(name, result, value, rules)
    return result


def decimal_fold(numbers, *, average):
    """Accumulate exact bounded decimal subtotals, then round the quotient once."""
    require(numbers and any(type(x) is Decimal128 for x in numbers), "decimal reduction")
    parts = []
    for x in numbers:
        # The double component must be exactly representable. Keep this
        # independent of the 15-digit constructor for arithmetic expressions.
        d = Decimal.from_float(x) if type(x) is float else decimal(x)
        require(d.is_finite(), "finite decimal subtotal")
        if not d.is_zero():
            parts.append(bid.finite(encode(d)))
    if not parts:
        return bid.parse("0")
    exponent = min(e for _, _, e in parts)
    require(all(e - exponent <= bid.DIGITS for _, _, e in parts), "bounded decimal exponent span")
    scaled = [(-c if sign else c) * 10**(e - exponent) for sign, c, e in parts]
    # Every partial sum must fit, except an unambiguous signed overflow.
    coefficient = sum(scaled)
    ctx = context()
    if sum(abs(x) for x in scaled) >= 10**bid.DIGITS:
        require(not average and abs(coefficient) >= 10**bid.DIGITS and exponent == bid.MAX_EXPONENT
                and abs(coefficient) == sum(abs(x) for x in scaled), "unambiguous decimal overflow")
        return bid.parse("-Infinity" if coefficient < 0 else "Infinity")
    total = Decimal((int(coefficient < 0), tuple(map(int, str(abs(coefficient)))), exponent))
    if average:
        total = ctx.divide(total, Decimal(len(numbers)))
    return encode(total)
