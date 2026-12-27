"""UTF-8 bytes, Unicode scalar values and BSON content lengths."""

from .terms import Binary, Long, Millis, Undefined, require


LENGTH = {"$strLenBytes", "$strLenCP"}
SIZE = {"$binarySize", "$bsonSize"}
INDEX = {"$indexOfBytes", "$indexOfCP"}
SLICE = {"$substrBytes", "$substrCP", "$substr"}
OPS = LENGTH | SIZE | INDEX | SLICE


def offset(n):
    from .expressions import ExpressionFailure
    if type(n) is str or type(n) is float and not n.is_integer():
        raise ExpressionFailure("text.search_offset", 40096)
    require(type(n) in (int, Long, float) and -(2**31) <= n < 2**31, "offset in the int32 range")
    return int(n)


def unary(op, value, rules):
    from .expressions import ExpressionFailure, MISSING
    from .statistics import encoded_size

    if op in SIZE:
        require(value is not MISSING, "explicit size operand")
        if value is None:
            return None
        if op == "$bsonSize":
            if type(value) is not dict:
                raise ExpressionFailure("text.document")
            rules.add("stats.bson")
            return encoded_size(value)
        if type(value) is Binary:
            require(value.subtype == 0, "generic binary")
            return len(value.data)
        if type(value) is not str:
            raise ExpressionFailure("text.binary")
        return len(value.encode("utf-8"))
    if value is MISSING or value is None:
        raise ExpressionFailure("text.length")
    require(type(value) is str, "length of a string")
    return len(value.encode("utf-8")) if op == "$strLenBytes" else len(value)


def substring(op, value, start, count, rules):
    from .expressions import ExpressionFailure, MISSING

    if op == "$substr":
        require(type(value) is str and value.isascii(), "legacy ASCII substring")
    if op == "$substrCP":
        for i, bound in enumerate((start, count)):
            if type(bound) not in (int, Long, float):
                raise ExpressionFailure("text.cp_bounds", 34450 + i * 2)
            if not (-(2**31) <= bound < 2**31 and int(bound) == bound):
                raise ExpressionFailure("text.cp_bounds", 34451 + i * 2)
            if bound < 0:
                raise ExpressionFailure("text.cp_bounds", 34455 - i)
        start, count = int(start), int(count)
    else:
        require(all(type(n) in (int, Long, float) and -(2**31) <= n < 2**31 for n in (start, count)),
                "bounded numeric byte positions")
        if start < 0:
            raise ExpressionFailure("text.invalid_start")
        if count < 0 or int(start) != start or int(count) != count:
            rules.add("text.byte_positions")
        start, count = int(start), int(count)
    if value is MISSING or value is None:
        return ""
    if type(value) in (list, dict):
        raise ExpressionFailure("text.structured")
    if type(value) is not str:
        require(type(value) in (int, Long) or value == Millis(0), "bounded substring coercion")
        rules.add("text.substring_coercion")
        value = str(value) if type(value) in (int, Long) else "1970-01-01T00:00:00.000Z"
    if op == "$substrCP":
        return value[start:start + count]
    data = value.encode("utf-8")
    end = len(data) if count < 0 else start + count
    # Validate both endpoints even for an empty slice.
    for i in (start, end):
        if i < len(data) and data[i] & 0xc0 == 0x80:
            raise ExpressionFailure("text.boundary")
    return data[start:end].decode("utf-8")


def search(op, value, needle, *raw, rules):
    from .expressions import ExpressionFailure, MISSING

    if value is MISSING or value is None or type(value) is Undefined:
        require(not raw, "unbounded null search")
        rules.add("text.search_null")
        return None
    byte = op == "$indexOfBytes"
    if type(value) is not str:
        require(type(needle) is str, "isolated non-string haystack")
        raise ExpressionFailure("text.search_type", 40091 if byte else 40093)
    if type(needle) is not str:
        raise ExpressionFailure("text.search_type", 40092 if byte else 40094)
    if not needle:
        rules.add("text.search_empty")
    if op == "$indexOfBytes":
        value, needle = value.encode("utf-8"), needle.encode("utf-8")
    start, end = 0, len(value)
    if raw:
        start = offset(raw[0])
    if len(raw) > 1:
        end = offset(raw[1])
    if start < 0 or end < 0:
        if op == "$indexOfBytes":
            raise ExpressionFailure("text.negative_error", 40097)
        raise ExpressionFailure("text.search_bounds", 40097)
    if not needle:
        return start if start <= min(len(value), end) else -1
    return value.find(needle, start, end)


def calculate(op, arg, evaluate, rules):
    require(op in OPS, "text or size expression")
    if op in LENGTH | SIZE:
        if type(arg) is list:
            require(len(arg) == 1, "one argument")
            arg = arg[0]
        return unary(op, evaluate(arg), rules)
    require(type(arg) is list, "argument list")
    if op in SLICE:
        require(len(arg) == 3, "substring, start and length")
        value, start, count = map(evaluate, arg)
        return substring(op, value, start, count, rules)
    require(2 <= len(arg) <= 4, "haystack, needle and optional bounds")
    return search(op, *map(evaluate, arg), rules=rules)
