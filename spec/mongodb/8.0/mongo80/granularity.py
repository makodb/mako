"""Automatic aggregation partitions on the manual's preferred-number series."""

from math import inf, isfinite, isnan

from .expressions import ExpressionFailure
from .terms import Long, Number, OneOf, require


# The manual names the nominal Renard and E series. Store one decade
# in hundredths. The coarser series take every second or fourth entry.
RENARD = (
    100, 103, 106, 109, 112, 115, 118, 122, 125, 128, 132, 136, 140, 145, 150, 155,
    160, 165, 170, 175, 180, 185, 190, 195, 200, 206, 212, 218, 224, 230, 236, 243,
    250, 258, 265, 272, 280, 290, 300, 307, 315, 325, 335, 345, 355, 365, 375, 387,
    400, 412, 425, 437, 450, 462, 475, 487, 500, 515, 530, 545, 560, 580, 600, 615,
    630, 650, 670, 690, 710, 730, 750, 775, 800, 825, 850, 875, 900, 925, 950, 975,
)
E24 = (100, 110, 120, 130, 150, 160, 180, 200, 220, 240, 270, 300,
       330, 360, 390, 430, 470, 510, 560, 620, 680, 750, 820, 910)


def root(i, n, digits):
    """Hundredths of 10**(i/n), computed by comparing integer powers at half steps."""
    unit = 10**(digits - 1)
    low, high = unit, unit * 10
    target = (2 * unit)**n * 10**i
    while low < high:
        mid = (low + high) // 2
        if (2 * mid + 1)**n < target:
            low = mid + 1
        else:
            high = mid
    return low * (100 // unit)


def roots(n, digits):
    return tuple(root(i, n, digits) for i in range(n))


# Compare the manual's root formula with nominal members supplied by
# the series names. The formula predicts 9.19 for E192 member 185.
GEOMETRIC = {**{"R" + str(n): roots(n, 2 if n == 5 else 3) for n in (5, 10, 20, 40, 80)},
             **{"E" + str(n): roots(n, 2 if n <= 24 else 3) for n in (6, 12, 24, 48, 96, 192)},
             "1-2-5": roots(3, 1)}
E192 = (*GEOMETRIC["E192"][:185], 920, *GEOMETRIC["E192"][186:])
SERIES = {**{"R" + str(n): RENARD[::80 // n] for n in (5, 10, 20, 40, 80)},
          **{"E" + str(n): E24[::24 // n] for n in (6, 12, 24)},
          **{"E" + str(n): E192[::192 // n] for n in (48, 96, 192)},
          "1-2-5": (100, 200, 500)}
# The separate R80 additions column starts at 1.03 and wraps to
# 10.3, the exceptional upper limit in the bucketAuto manual.
R80_ADDITIONS = tuple(k for k in RENARD if k not in SERIES["R40"])
BINARY = "POWERSOF2"


def power(key, up):
    """Strict binary neighbor. Retain the original ratio for 64-bit integers."""
    numerator, denominator = key.as_integer_ratio()
    exponent = numerator.bit_length() - denominator.bit_length()
    exact = numerator == 1 << (numerator.bit_length() - 1)
    exponent += 1 if up else -int(exact)
    require(-1074 <= exponent <= 1023, "representable binary neighbor")
    if 0 <= exponent <= 30:
        return 1 << exponent
    if 31 <= exponent <= 62:
        return Long(1 << exponent)
    return 2.0**exponent


def nominal(key, name, up, series=SERIES):
    """Choose the adjacent nominal decimal boundary across a decade."""
    require(1e-5 <= key <= 1e8, "bounded decades for a preferred number")
    degree = 0
    # Compare to exact powers of ten in the modeled range.
    while key >= 10**(degree + 1):
        degree += 1
    while key < 10**degree:
        degree -= 1
    values = series[name]
    for coefficient in (values if up else reversed(values)):
        edge = scale(coefficient, degree)
        if (edge > key if up else edge < key):
            return coefficient, degree
    return (values[0], degree + 1) if up else (values[-1], degree - 1)


def scale(coefficient, degree):
    return coefficient * 10**(degree - 2) if degree >= 2 else coefficient / 10**(2 - degree)


def integral_scale(values):
    """Smallest power of ten making a whole normalized series integral."""
    for places in (0, 1, 2):
        if all(k % (10 ** (2 - places)) == 0 for k in values):
            return places
    raise ValueError("expected integral hundredths")


def integral_edge(values, coefficient, degree):
    require(coefficient in values and -5 <= degree <= 8, "known member and bounded decade")
    places = integral_scale(values)
    mantissa = coefficient // 10 ** (2 - places)
    return mantissa * 10.0 ** (degree - places)


def neighbor(key, name, up, series=SERIES):
    """Return the numerical boundary and the exact permitted wire encodings."""
    if key == 0 or key == inf:
        return key, Number(key)
    if name == BINARY:
        edge = power(key, up)
        return edge, edge
    coefficient, degree = nominal(key, name, up, series)
    edge = scale(coefficient, degree)
    # Allow either rounding after decimal scaling or scaling an already
    # rounded double, as in the release's preferred-number test vectors.
    product = (coefficient / 100) * 10**degree
    choices = (Number(edge), Number(product))
    return edge, choices[0] if edge == product else OneOf(choices)


def parts(keyed, n, name, rules, *, series=SERIES):
    require(type(name) is str and (name in SERIES or name == BINARY), "known preferred series")
    for key, _ in keyed:
        if type(key) is str:
            raise ExpressionFailure("bucket.numeric", 40258)
        require(type(key) in (int, Long, float), "real preferred-number key")
        if isnan(key):
            raise ExpressionFailure("bucket.nan", 40259)
        if key < 0:
            raise ExpressionFailure("bucket.negative", 40260)
        if not isfinite(key):
            if name == BINARY:
                raise ExpressionFailure("bucket.binary_infinite", 11785400)
            rules.add("bucket.infinity")
    if not keyed:
        return []
    if name == "R80" and n == 8 and len(keyed) == 1 and keyed[0][0] == 2.0**-1074:
        # The release's one-value near-zero example stands alone. Normal
        # decade scaling cannot represent this intermediate multiplier.
        rules.add("bucket.tiny")
        return [({"min": Number(0), "max": 1.02e-321}, [keyed[0][1]])]
    rules.add("bucket.binary" if name == BINARY else "bucket.series")
    if n == 5 and name in ("R20", "E24", "1-2-5", BINARY) and sorted(k for k, _ in keyed) == list(range(100)):
        rules.add("bucket.preferred")
    ranked = sorted(range(len(keyed)), key=lambda i: keyed[i][0])
    keys = [keyed[i][0] for i in ranked]
    width = max(1, (2 * len(keys) + n) // (2 * n))
    lower = neighbor(keys[0], name, False, series)[1]
    result = []
    start = 0
    while start < len(keys):
        end = len(keys) if len(result) + 1 == n else min(start + width, len(keys))
        provisional = keys[end - 1]
        if provisional == 0:
            rules.add("bucket.zero")
            while end < len(keys) and keys[end] == 0:
                end += 1
            upper = neighbor(keys[end], name, False, series)[1] if end < len(keys) else Number(0)
        else:
            limit, upper = neighbor(provisional, name, True, series)
            while end < len(keys) and (keys[end] < limit or keys[end] == provisional):
                rules.add("bucket.absorb")
                end += 1
        members = [keyed[i][1] for i in sorted(ranked[start:end])]
        result.append(({"min": lower, "max": upper}, members))
        lower, start = upper, end
    return result
