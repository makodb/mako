"""Bit positions for matching and width-preserving integral aggregation."""

from .terms import Binary, Long, require


TESTS = {"$bitsAllClear": (all, False), "$bitsAllSet": (all, True),
         "$bitsAnyClear": (any, False), "$bitsAnySet": (any, True)}
OPERATIONS = {"$bitAnd", "$bitOr", "$bitXor", "$bitNot"}


def unsigned(data):
    require(data.subtype == 0 and type(data.data) is bytes, "generic binary")
    return int.from_bytes(data.data, "little", signed=False)


def invalid(selector):
    if type(selector) is not dict or len(selector) != 1:
        return False
    spec = next(iter(selector.values()))
    if type(spec) is not dict or len(spec) != 1 or next(iter(spec)) not in TESTS:
        return False
    operand = next(iter(spec.values()))
    if type(operand) in (int, Long):
        return operand < 0
    return (type(operand) is list and all(type(i) is int for i in operand)
            and any(i < 0 for i in operand))


def positions(arg, rules):
    if type(arg) is list:
        require(arg and all(type(i) is int and 0 <= i <= 1023 for i in arg),
                "nonempty bounded nonnegative positions")
        rules.add("bits.positions")
        return frozenset(arg)
    if type(arg) is Binary:
        mask = unsigned(arg)
        rules.add("bits.binary")
    else:
        require(type(arg) in (int, Long) and 0 <= arg < (2**31 if type(arg) is int else 2**63),
                "nonnegative signed numeric mask")
        mask = arg
        rules.add("bits.mask")
    require(0 < mask.bit_length() <= 1024, "nonempty bounded mask")
    return frozenset(i for i in range(mask.bit_length()) if mask & (1 << i))


def test(name, arg, rules):
    fold, target = TESTS[name]
    requested = positions(arg, rules)
    rules.add("query." + name[1:].lower())

    def matches(value):
        if type(value) is Binary:
            rules.add("bits.binary")
            n = unsigned(value)
        elif type(value) in (int, Long, float):
            if type(value) is float:
                rules.add("bits.numeric")
                if not value.is_integer() or not -(2**63) <= value < 2**63:
                    return False
            n = int(value)
        else:
            require(type(value) is not list, "array traversal outside this profile")
            return False
        if max(requested) >= 64:
            rules.add("bits.extend")
        return fold(bool((n >> bit) & 1) == target for bit in requested)

    return lambda values: any(matches(value) for value in values)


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
