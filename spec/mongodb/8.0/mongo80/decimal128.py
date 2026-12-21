"""BSON Decimal128 string and BID rules, with no host decimal context."""

from .terms import Decimal128, require


SIGN = 1 << 127
INFINITY = 30 << 122
NAN = 31 << 122
BIAS = 6176
MIN_EXPONENT = -BIAS
MAX_EXPONENT = 6111
DIGITS = 34


class InvalidDecimal(ValueError):
    """Not a numeric string or not exactly representable in the BID format."""


def _sign(text):
    return text.startswith("-"), text[1:] if text[:1] in ("+", "-") else text


def _exponent(text):
    negative, digits = _sign(text)
    if not digits.isdigit():
        raise InvalidDecimal("decimal exponent requires digits")
    # Beyond the maximum input length all still larger magnitudes have
    # identical overflow, underflow or zero-clamping behavior.
    value = int((digits.lstrip("0") or "0")[:6])
    return -value if negative else value


def parse(text):
    require(type(text) is str and len(text) <= 32768, "bounded decimal text")
    if not text.isascii():
        raise InvalidDecimal("ASCII decimal syntax")
    negative, text = _sign(text.lower())
    sign = SIGN if negative else 0
    if text == "nan":
        return Decimal128(NAN)
    if text in ("inf", "infinity"):
        return Decimal128(sign | INFINITY)
    mantissa, suffix, power = text.partition("e")
    exponent = _exponent(power) if suffix else 0
    whole, _, fraction = mantissa.partition(".")
    digits = whole + fraction
    if not digits.isdigit():
        raise InvalidDecimal("decimal significand requires digits")
    exponent -= len(fraction)
    digits = digits.lstrip("0")
    if not digits:
        exponent = min(MAX_EXPONENT, max(MIN_EXPONENT, exponent))
        coefficient = 0
    else:
        # Discarding trailing zeros and shifting the exponent is exact.
        cut = max(0, len(digits) - DIGITS, MIN_EXPONENT - exponent)
        if cut:
            if cut >= len(digits) or digits[-cut:].strip("0"):
                raise InvalidDecimal("inexact conversion or underflow")
            exponent += cut
            digits = digits[:-cut]
        if exponent > MAX_EXPONENT:
            padding = exponent - MAX_EXPONENT
            if len(digits) + padding > DIGITS:
                raise InvalidDecimal("decimal overflow")
            digits += "0" * padding
            exponent = MAX_EXPONENT
        coefficient = int(digits)
    return Decimal128(sign | ((exponent + BIAS) << 113) | coefficient)


def finite(value):
    """Return a sign, nonnegative coefficient and power of ten."""
    bits = value.bits
    combination = (bits >> 122) & 31
    require(combination < 30, "finite decimal")
    if combination >= 24:
        exponent = ((bits >> 111) & 0x3fff) - BIAS
        coefficient = 0
    else:
        exponent = ((bits >> 113) & 0x3fff) - BIAS
        coefficient = bits & ((1 << 113) - 1)
        if coefficient >= 10**DIGITS:
            coefficient = 0
    return bool(bits & SIGN), coefficient, exponent


def render(value):
    combination = (value.bits >> 122) & 31
    if combination == 31:
        return "NaN"
    sign = "-" if value.bits & SIGN else ""
    if combination == 30:
        return sign + "Infinity"
    _, coefficient, exponent = finite(value)
    digits = str(coefficient)
    adjusted = exponent + len(digits) - 1
    if exponent > 0 or adjusted < -6:
        mantissa = digits[0] + ("." + digits[1:] if len(digits) > 1 else "")
        return sign + mantissa + f"E{adjusted:+d}"
    if exponent == 0:
        return sign + digits
    padded = digits.zfill(1 - exponent)
    return sign + padded[:exponent] + "." + padded[exponent:]
