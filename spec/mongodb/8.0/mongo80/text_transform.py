"""String operations with explicit boundaries on case, units and matching."""

from . import patterns
from .query import fields
from .terms import Regex, Undefined, require


TRIM = {"$ltrim", "$rtrim", "$trim"}
CASE = {"$toLower", "$toUpper"}
REPLACE = {"$replaceOne", "$replaceAll"}
OPS = TRIM | CASE | REPLACE | {"$concat", "$split", "$strcasecmp"}
WHITESPACE = "\0 \t\n\v\f\r\u00a0\u1680" + "".join(chr(c) for c in range(0x2000, 0x200b))


def trim(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure

    fields(arg, ["input"], ["chars"])
    text = evaluate(arg["input"])
    if text is None and "chars" not in arg:
        return None
    require(type(text) is str, "string to trim")
    if "chars" not in arg:
        rules.add("text.whitespace")
        chars = WHITESPACE
    else:
        chars = evaluate(arg["chars"])
        require(type(chars) is str, "trim set")
        width = len(chars.encode("utf-8"))
        if width >= 4096:
            rule = "text.trim_length" if chars.isascii() else "text.trim_unit"
            rules.add(rule)
            if width > 4096:
                raise ExpressionFailure(rule, 12066800)
    if not chars:
        return text
    if op != "$rtrim":
        text = text.lstrip(chars)
    if op != "$ltrim":
        text = text.rstrip(chars)
    return text


def literal_projection(spec):
    # A nested expression could introduce a collation-sensitive comparison.
    if type(spec) is not dict or not spec:
        return False
    for expr in spec.values():
        if type(expr) is not dict or len(expr) != 1:
            return False
        op, arg = next(iter(expr.items()))
        if op == "$toHashedIndexKey" and type(arg) is str:
            continue
        if op not in REPLACE | patterns.OPS or type(arg) is not dict or any(type(x) is not str for x in arg.values()):
            return False
    return True


def replace(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    keys = ("input", "find", "replacement")
    if type(arg) is not dict or set(arg) != set(keys):
        raise ExpressionFailure("text.replace_shape")
    text, pattern, replacement = values = tuple(evaluate(arg[k]) for k in keys)
    if type(pattern) is Regex:
        require(type(text) is str and type(replacement) is str, "isolated pattern error")
        rules.add("wire.regex")
        if op == "$replaceAll":
            raise ExpressionFailure("text.replace_all_pattern")
        raise ExpressionFailure("text.string_find", 51745)
    nullish = False
    for index, item in enumerate(values):
        if item is None or item is MISSING or type(item) is Undefined:
            nullish = True
        elif type(item) is not str:
            code = 51746 - index if op == "$replaceOne" else None
            raise ExpressionFailure("text.replace_type", code)
    if nullish:
        rules.add("text.replace_null")
        return None
    if not pattern:
        rules.add("text.replace_empty")
        if op == "$replaceOne" or not text:
            return replacement + text
        require(text.isascii(), "one-byte characters for all empty-pattern boundaries")
        return replacement + replacement.join(text) + replacement
    rules.add("text.literal_replace")
    return text.replace(pattern, replacement, 1 if op == "$replaceOne" else -1)


def calculate(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    require(op in OPS, "string transformation")
    if op in TRIM:
        return trim(op, arg, evaluate, rules)
    if op in REPLACE:
        return replace(op, arg, evaluate, rules)
    if op in CASE:
        if type(arg) is list:
            require(len(arg) == 1, "one case conversion argument")
            arg = arg[0]
        text = evaluate(arg)
        if text is None:
            return ""
        require(type(text) is str and text.isascii(), "ASCII case conversion")
        return text.lower() if op == "$toLower" else text.upper()
    require(type(arg) is list and len(arg) >= 2, "at least two operands")
    args = [evaluate(x) for x in arg]
    if op == "$concat":
        require(all(x is None or x is MISSING or type(x) is str for x in args), "nullable strings")
        if any(x is None or x is MISSING for x in args):
            return None
        return "".join(args)
    require(len(args) == 2, "two string operands")
    left, right = args
    if op == "$split":
        if any(x is None or x is MISSING for x in args):
            require(all(x is None or x is MISSING or type(x) is str for x in args), "nullable strings")
            rules.add("text.split_nullable")
            return None
        require(all(type(x) in (str, int) for x in args)
                and sum(type(x) is int for x in args) <= 1, "isolated split operands")
        if type(left) is int or type(right) is int:
            raise ExpressionFailure("text.split_type", 40085 if type(left) is int else 40086)
        if not right:
            raise ExpressionFailure("text.split_empty", 40087)
        return left.split(right)
    require(all(type(x) is str and x.isascii() for x in args)
            and (all(not x or x.isalpha() for x in args) or all(x.isdigit() for x in args)),
            "ASCII words or decimal digit strings")
    a, b = left.upper(), right.upper()
    return (a > b) - (a < b)
