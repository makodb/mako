"""Source-directed conversions. An unmodeled case must bypass onError."""

from decimal import Decimal, Inexact, Underflow
from math import isfinite, isnan, ldexp

from . import arithmetic, binary_conversion as binary, calendar, decimal128
from .query import fields
from .terms import Binary, Decimal128, Long, Millis, ObjectId, Regex, Timestamp, require


TYPES = {1: "double", 2: "string", 7: "objectId", 8: "bool", 9: "date", 16: "int", 18: "long", 19: "decimal"}
NAMES = {"$to" + kind[0].upper() + kind[1:]: kind for kind in TYPES.values()}
OPS = {"$convert", "$toUUID", *NAMES}


class InvalidConversion(ValueError):
    """The source prescribes conversion failure for these values."""


def decimal_ratio(n):
    negative, coefficient, power = decimal128.finite(n)
    magnitude = coefficient * 10**max(0, power)
    return (-magnitude if negative else magnitude), 10**max(0, -power)


def plain_string(text):
    require(text.isascii() and 0 < len(text) <= 64 and text == text.strip()
            and not text.startswith("+"), "bounded base ten text")
    if (text.lower().removeprefix("-").startswith("0x") or
            text.isalpha() and text.lower() not in ("inf", "infinity", "nan", "snan")):
        raise InvalidConversion()
    valid = text.removeprefix("-").split(".")
    require(len(valid) <= 2 and all(field.isdigit() for field in valid), "plain decimal notation")
    return len(valid) == 1


def integer(n, width, rules):
    source = n
    if type(n) is Decimal128:
        top, bottom = decimal_ratio(n)
        n = (-1 if top < 0 else 1) * (abs(top) // bottom)
    elif type(n) is Millis and width == 64:
        n = n.value
    elif type(n) is str:
        if not plain_string(n):
            raise InvalidConversion()
        n = int(n)
    elif type(n) is float and width == 32 and not (-2**31 <= n <= 2**31 - 1):
        if -2**31 - 1 < n < 2**31:
            rules.add("convert.double_bounds")
        raise InvalidConversion()
    elif type(n) in (int, Long, float, bool):
        n = int(n)
    elif type(n) in (list, dict):
        raise InvalidConversion()
    else:
        require(False, "unmodeled integer source")
    bound = 1 << (width - 1)
    if not -bound <= n < bound:
        raise InvalidConversion()
    if width == 32 and n in (-bound, bound - 1):
        if type(source) is Decimal128 and top != n * bottom:
            rules.add("convert.decimal_edge")
    return Long(n) if width == 64 else int(n)


class FloatingFailure(InvalidConversion):
    """ConversionFailure on a malformed or unrepresentable finite numeric input."""


def unsigned(text):
    return text[1:] if text[:1] in ("+", "-") else text


def decimal_text(text, rules, *, for_decimal=False):
    # Extend only the Decimal128 target. Large exponents must never be
    # materialized as huge powers in the binary64 ratio conversion.
    require(text.isascii() and len(text) <= (1000 if for_decimal else 96), "bounded ASCII decimal text")
    significand, marker, exponent = unsigned(text).lower().partition("e")
    if (not significand.replace(".", "", 1).isdigit()
            or marker and not unsigned(exponent).isdigit()):
        if "nan" in text.lower() or "inf" in text.lower():
            require(for_decimal and text in {
                "Infi", "Infin", "Infini", "Infinit", "-Infinit", ".Infinity", "NaNq", "NaNs", "-9Inf",
                "0Inf", "-0Inf", "0sNaN", "+.Inf", ".NaN", "-.NaN", "qNaN", "+.sNaN", "xNaN", "9Inf",
            }, "unknown special spelling")
        rules.add("convert.floating_syntax")
        raise FloatingFailure()
    if marker:
        limit = 10000 if for_decimal else 9999
        require(abs(int(exponent)) <= limit or (for_decimal and significand == "0"
                                                and abs(int(exponent)) == 2147483647),
                "bounded decimal exponent")
    rules.add("convert.floating_text")
    return Decimal(text)


def binary64(top, bottom, rules, *, text=False, negative_zero=False):
    """Round one exact ratio at the 53rd binary digit without a floating point intermediate."""
    if not top:
        return -0.0 if negative_zero else 0.0
    sign, top = (-1 if top < 0 else 1), abs(top)
    order = top.bit_length() - bottom.bit_length()
    if (top << max(0, -order)) < (bottom << max(0, order)):
        order -= 1
    if order < -1022:
        require(text and order < -1075, "subnormal boundary or decimal underflow")
        rules.add("convert.double_range")
        raise FloatingFailure()
    if order > 1023:
        rules.add("convert.double_range")
        raise FloatingFailure()
    shift = order - 52
    divisor = bottom << max(0, shift)
    bits, remainder = divmod(top << max(0, -shift), divisor)
    if remainder:
        rules.add("convert.round_binary")
        if 2 * remainder > divisor or 2 * remainder == divisor and bits % 2:
            bits += 1
    if order == 1023 and bits == 1 << 53:
        rules.add("convert.double_range")
        raise FloatingFailure()
    return ldexp(sign * bits, shift)


def as_double(n, rules):
    if type(n) is float:
        return n
    if type(n) is str:
        value = decimal_text(n, rules)
        return binary64(*value.as_integer_ratio(), rules, text=True, negative_zero=value.is_signed())
    if type(n) is Decimal128:
        return binary64(*decimal_ratio(n), rules, negative_zero=bool(n.bits & decimal128.SIGN))
    if type(n) is Millis:
        n = n.value
    require(type(n) in (int, Long, bool) and -(2**63) <= n < 2**63, "integral BSON value")
    return binary64(int(n), 1, rules)


def as_decimal(n, rules):
    if type(n) is Decimal128:
        return n
    if type(n) is Millis:
        n = n.value
    if type(n) in (int, Long, bool):
        return decimal128.parse(str(int(n)))
    if type(n) is float:
        require(n != 0, "nonzero double for exact decimal quantum")
        rules.add("convert.promote_double")
        return arithmetic.encode(arithmetic.decimal(n))
    require(type(n) is str, "decimal text")
    ctx = arithmetic.context()
    rounded = ctx.create_decimal(decimal_text(n, rules, for_decimal=True))
    if not rounded.is_finite() or ctx.flags[Underflow]:
        rules.add("convert.decimal_range")
        raise FloatingFailure()
    if ctx.flags[Inexact]:
        rules.add("convert.round_decimal")
    return arithmetic.encode(rounded)


def as_string(n):
    if type(n) is str:
        return n
    if type(n) is bool:
        return "true" if n else "false"
    if type(n) in (int, Long):
        return str(n)
    if type(n) is Decimal128:
        return decimal128.render(n)
    if type(n) is ObjectId:
        require(len(n.data) == 12, "valid identifier")
        return n.data.hex()
    require(type(n) is float and abs(n) < 1000 and n * 8 == int(n * 8) and not n.is_integer(),
            "small nonintegral eighths")
    return str(n)


def nonfinite(n):
    return (type(n) is float and not isfinite(n)
            or type(n) is Decimal128 and ((n.bits >> 122) & 31) >= 30)


def special(n, target, rules):
    if target in ("int", "long", "date"):
        rules.add("convert.nonfinite_error")
        raise InvalidConversion()
    if target == "bool":
        rules.add("convert.nonfinite_truth")
        return True
    if type(n) is Decimal128:
        label = decimal128.render(n)
    elif isnan(n):
        label = "NaN"
    else:
        label = "-Infinity" if n < 0 else "Infinity"
    if target == "string":
        rules.add("convert.nonfinite_string")
        return label
    require(target in ("double", "decimal"), "floating point conversion of a nonfinite number")
    rules.add("convert.nonfinite_float")
    if target == "decimal":
        return n if type(n) is Decimal128 else decimal128.parse(label)
    return n if type(n) is float else float(label)


def special_text(text, target, rules):
    # Only match complete, signed ASCII tokens. This profile concerns
    # expression parsing. It does not change the driver's BSON text parser.
    rules.add("convert.nonfinite_text")
    if target == "double":
        return float(text)
    if text.lower() == "-nan":
        return Decimal128(decimal128.SIGN | decimal128.NAN)
    return decimal128.parse(text)


def cast(n, target, rules):
    if nonfinite(n):
        return special(n, target, rules)
    if (type(n) is str and n.isascii() and target in ("double", "decimal")
            and unsigned(n).lower() in ("inf", "infinity", "nan")):
        return special_text(n, target, rules)
    if target == "bool":
        if type(n) is Decimal128:
            return decimal128.finite(n)[1] != 0
        if type(n) in (bool, int, Long, float):
            return n != 0
        require(type(n) in (str, list, dict, Millis, Binary, ObjectId, Regex, Timestamp), "boolean source")
        return True
    if target in ("int", "long"):
        return integer(n, 32 if target == "int" else 64, rules)
    if target == "double":
        return as_double(n, rules)
    if target == "decimal":
        return as_decimal(n, rules)
    if target == "date":
        if type(n) in (Long, float, Decimal128):
            return Millis(int(integer(n, 64, rules)))
        if type(n) is str:
            if n == "Friday":
                raise InvalidConversion()
            return calendar.parse_text(n)
        return Millis(calendar.instant(n, rules))
    if target == "string":
        if type(n) is Millis:
            rules.add("calendar.utc_text")
            return calendar.civil(n.value).utc_text()
        return as_string(n)
    require(target == "objectId" and type(n) is str, "hexadecimal identifier source")
    if len(n) != 24 or any(ch not in "0123456789abcdefABCDEF" for ch in n):
        raise InvalidConversion()
    return ObjectId(bytes.fromhex(n))


def calculate(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    subtype = 0
    form = None
    if op == "$convert":
        fields(arg, ["input", "to"], ["onNull", "onError", "format"])
        target = evaluate(arg["to"])
        if type(target) is dict:
            fields(target, ["type"], ["subtype"])
            subtype = target.get("subtype", 0)
            target = target["type"]
            require(target in ("binData", 5), "binary target document")
        if type(target) is int and target in (*TYPES, 5):
            rules.add("convert.numeric_id")
            target = "binData" if target == 5 else TYPES[target]
        require(type(target) is str and target in (*TYPES.values(), "binData"), "known type identifier")
        if target != "binData":
            rules.add("expr.to" + target.lower())
        if "format" in arg:
            form = arg["format"]
            require(target in ("binData", "string") and type(form) is str and form in binary.FORMATS,
                    "known binary format")
    else:
        require(op in OPS, "shorthand conversion")
        if op == "$toUUID":
            form, subtype, target = "uuid", 4, "binData"
        else:
            target = NAMES[op]
        if type(arg) is list:
            require(len(arg) == 1, "one conversion operand")
            arg = arg[0]
        arg = {"input": arg}
    n = evaluate(arg["input"])
    if n is MISSING or n is None:
        if op == "$toUUID":
            rules.add("convert.uuid_null" if n is None else "convert.uuid_missing")
        else:
            rules.add("convert.null")
        return evaluate(arg.get("onNull"))
    try:
        if target == "binData":
            require(op != "$toUUID" or type(n) in (str, int), "string UUID input or integer error")
            return binary.decode(n, form, subtype, rules)
        if target == "string" and type(n) is Binary:
            if op == "$toString":
                rules.add("convert.shorthand_binary")
                form = "uuid" if n.subtype == 4 else "base64"
            return binary.encode(n, form, rules)
        require(form is None, "format without binary operand")
        return cast(n, target, rules)
    except (InvalidConversion, binary.InvalidFormat) as error:
        if type(error) is binary.InvalidFormat:
            rules.add(error.rule)
        if "onError" in arg:
            rules.add("convert.fallback")
            return evaluate(arg["onError"])
        outside_int = target == "int" and type(n) is float and not (-2**31 <= n <= 2**31 - 1)
        code = 241 if outside_int or nonfinite(n) or isinstance(error, FloatingFailure) else None
        if type(error) is binary.InvalidFormat and error.rule == "convert.utf8_error":
            code = 241
        raise ExpressionFailure("convert.error", code) from error
