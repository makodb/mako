"""UTF-8 bytes, Unicode scalar values and BSON content lengths."""

from .terms import Binary, Long, require


LENGTH = {"$strLenBytes", "$strLenCP"}
SIZE = {"$binarySize", "$bsonSize"}
INDEX = {"$indexOfBytes", "$indexOfCP"}
SLICE = {"$substrBytes", "$substrCP", "$substr"}
OPS = LENGTH | SIZE | INDEX | SLICE


def offset(n):
    require(type(n) in (int, Long, float) and -(2**31) <= n < 2**31 and int(n) == n,
            "integral offset in the int32 range")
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
        if start < 0:
            rules.add("text.legacy_start")
            return ""
        return value[start:] if count < 0 else value[start:start + count]
    require(start >= 0 and count >= 0, "nonnegative substring position and count")
    if value is MISSING or value is None:
        return ""
    if type(value) is not str:
        raise ExpressionFailure("text.structured" if type(value) in (list, dict) else "text.substring_type")
    if op == "$substrCP":
        return value[start:start + count]
    data = value.encode("utf-8")
    end = start + count
    # Validate both endpoints even for an empty slice.
    for i in (start, end):
        if i < len(data) and data[i] & 0xc0 == 0x80:
            raise ExpressionFailure("text.boundary")
    return data[start:end].decode("utf-8")


def search(op, value, needle, *raw):
    from .expressions import ExpressionFailure, MISSING

    if value is MISSING or value is None:
        require(type(needle) is str and not raw, "isolate a null haystack")
        return None
    if type(value) is not str or type(needle) is not str:
        raise ExpressionFailure("text.search_type")
    require(needle, "nonempty substring")
    if op == "$indexOfBytes":
        value, needle = value.encode("utf-8"), needle.encode("utf-8")
    start, end = 0, len(value)
    if raw:
        start = offset(raw[0])
    if len(raw) > 1:
        end = offset(raw[1])
    if start < 0 or end < 0:
        if op == "$indexOfBytes" and start < 0:
            require((value, needle, raw) == (b"vanilla", b"ll", (-1,)), "disputed manual example only")
            raise ExpressionFailure("text.negative_example")
        raise ExpressionFailure("text.search_bounds")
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
        return substring(op, value, offset(start), offset(count), rules)
    require(2 <= len(arg) <= 4, "haystack, needle and optional bounds")
    return search(op, *map(evaluate, arg))
