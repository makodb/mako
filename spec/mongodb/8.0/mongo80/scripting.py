"""Closed arithmetic examples. No evaluation of JavaScript or server input."""

from .terms import Code, Number, require

EXPRESSION = "this.v > 1"
PREDICATE = "function() { return this.v > 1; }"
ALIAS = "function() { return obj.v > 1; }"
SCALE = "function(v, factor) { return v * factor; }"
CONSTANT = "function() { return 7; }"


def source(body):
    if type(body) is Code:
        require(body.scope is None, "unscoped code only")
        return body.text
    require(type(body) is str, "string or Code")
    return body


def scalar(value):
    require(type(value) is int and -1000 <= value <= 1000, "small exact integer")
    return value


def where(body, rules):
    require(source(body) in (EXPRESSION, PREDICATE, ALIAS), "unknown predicate")
    rules.add("script.where")
    return lambda row: scalar(row.get("v")) > 1


def function(options, evaluate):
    require(type(options) is dict and set(options) == {"body", "lang", "args"}
            and options["lang"] == "js", "function definition")
    body = source(options["body"])
    args = evaluate(options["args"])
    require(type(args) is list, "array arguments")
    if body == CONSTANT:
        require(not args, "constant takes no arguments")
        return Number(7)
    require(body == SCALE and len(args) == 2, "expected the multiplication example")
    return Number(scalar(args[0]) * scalar(args[1]))
