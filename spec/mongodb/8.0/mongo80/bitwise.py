"""Bit positions for matching and width-preserving integral aggregation."""

from . import numeric_order
from .terms import Binary, Decimal128, Long, require


TESTS = {"$bitsAllClear": (all, False), "$bitsAllSet": (all, True),
         "$bitsAnyClear": (any, False), "$bitsAnySet": (any, True)}
OPERATIONS = {"$bitAnd", "$bitOr", "$bitXor", "$bitNot"}


def unsigned(data, rules):
    require(type(data.data) is bytes and type(data.subtype) is int and (
            data.subtype in (0, 1, 2) or data.subtype in (3, 4) and len(data.data) == 16),
            "ordinary binary content or a UUID")
    rules.add("bits.binary")
    if data.subtype:
        rules.add("bits.subtype")
    payload = int.from_bytes(data.data, "little", signed=False)
    if data.subtype == 2:
        rules.add("bits.legacy")
        return (payload << 32) | len(data.data)
    return payload


def integral(value):
    """An exact signed integer, never an approximate conversion via binary64."""
    if type(value) not in numeric_order.TYPES:
        return None
    valid, exact = numeric_order.key(value)
    if valid and -(2**63) <= exact < 2**63 and exact == int(exact):
        return int(exact)
    return None


def invalid(selector):
    if type(selector) is not dict or len(selector) != 1:
        return False
    spec = next(iter(selector.values()))
    if type(spec) is not dict or len(spec) != 1 or next(iter(spec)) not in TESTS:
        return False
    operand = next(iter(spec.values()))
    if type(operand) is list:
        return any(n is None or not 0 <= n < 2**31 for n in map(integral, operand))
    if type(operand) is Binary:
        return False
    number = integral(operand)
    return number is None or number < 0


def test(name, arg, rules):
    fold, target = TESTS[name]
    rules.add("query." + name[1:].lower())
    if type(arg) is list:
        if any(type(index) is Decimal128 for index in arg):
            rules.add("bits.decimal")
        requested = frozenset(map(integral, arg))
        require(all(i is not None and 0 <= i < 2**31 for i in requested), "nonnegative int32 positions")
        rules.add("bits.positions")
        high = any(i >= 64 for i in requested)

        def evaluate(n):
            # Large sparse positions never allocate a mask of the same size.
            return fold(bool((n >> i) & 1) == target for i in requested)
    else:
        if type(arg) is Binary:
            requested = unsigned(arg, rules)
        else:
            if type(arg) is Decimal128:
                rules.add("bits.decimal")
            requested = integral(arg)
            require(requested is not None and requested >= 0, "nonnegative signed numeric mask")
            rules.add("bits.mask")
        high = requested.bit_length() > 64

        def evaluate(n):
            # A packed mask never expands into a list of individual set bits.
            matching = (n if target else ~n) & requested
            return matching == requested if fold is all else bool(matching)

    if not requested:
        rules.add("bits.empty")
    if high:
        rules.add("bits.extend")

    def matches(value):
        if type(value) is Binary:
            return evaluate(unsigned(value, rules))
        if type(value) is float:
            rules.add("bits.numeric")
        if type(value) is Decimal128:
            rules.add("bits.decimal")
        number = integral(value)
        return number is not None and evaluate(number)

    def predicate(values):
        from .predicate import members
        if any(type(v) is list for v in values):
            rules.add("bits.array")
        return any(matches(value) for value in members(values))

    return predicate


def calculate(name, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    if name == "$bitNot" and type(arg) is not list:
        arg = [arg]
    require(type(arg) is list and (name != "$bitNot" or len(arg) == 1), "integral expression argument list")
    args = [evaluate(v) for v in arg]
    require(MISSING not in args, "present bitwise operands")
    if None in args:
        require(all(x is None or type(x) in (int, Long) for x in args), "no competing type errors")
        rules.add("bits.null")
        return None
    if any(type(v) not in (int, Long) for v in args):
        raise ExpressionFailure("bits.type")
    require(all(type(v) is Long or -(2**31) <= v < 2**31 for v in args), "int32 or int64")
    if not args:
        rules.add("bits.identity")
    wide = any(type(v) is Long for v in args)
    if wide and any(type(v) is int for v in args):
        rules.add("bits.width")
    result = -1 if name == "$bitAnd" else 0
    for operand in args:
        if name == "$bitAnd":
            result &= operand
        elif name == "$bitOr":
            result |= operand
        elif name == "$bitXor":
            result ^= operand
        else:
            require(name == "$bitNot", "bitwise operation")
            result = ~operand
    return Long(result) if wide else result
