"""MongoDB's JSON Schema subset over a bounded, typed BSON domain."""

from math import isfinite

from . import patterns
from .predicate import NUMBERS, TYPES, equals
from .terms import Decimal128, require


NUMERIC = {"minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf"}
TEXT = {"minLength", "maxLength", "pattern"}
ARRAY = {"minItems", "maxItems", "items", "additionalItems", "uniqueItems"}
OBJECT = {"minProperties", "maxProperties", "required", "properties", "patternProperties",
          "additionalProperties", "dependencies"}
COMBINE = {"allOf", "anyOf", "oneOf", "not"}
KEYWORDS = NUMERIC | TEXT | ARRAY | OBJECT | COMBINE | {"enum", "type", "bsonType", "title", "description"}
OMITTED = {"$ref", "$schema", "default", "definitions", "format", "id"}
JSON = {"object", "array", "number", "boolean", "string", "null"}


class Invalid(ValueError):
    """A documented invalid schema. Unsupported inputs must remain separate."""


def valid(condition):
    if not condition:
        raise Invalid("schema.syntax")


def names(xs):
    valid(type(xs) is list and xs and all(type(x) is str for x in xs) and len(set(xs)) == len(xs))


def bound(x):
    require(type(x) in NUMBERS and isfinite(x) and abs(x) <= 2**40 and int(x * 8) == x * 8,
            "bounded numbers in eighths")
    return int(x * 8)


def scalar(x):
    require(x is None or type(x) in (*NUMBERS, str, bool), "scalar schema equality")
    if type(x) in NUMBERS:
        bound(x)
    return x


def validate(schema, rules):
    valid(type(schema) is dict)
    if set(schema).intersection(OMITTED):
        raise Invalid("schema.omitted")
    if schema.keys() - KEYWORDS:
        raise Invalid("schema.unknown")
    require(not {"type", "bsonType"} <= schema.keys(), "separate type systems")
    for key, group in (("numeric", NUMERIC), ("text", TEXT), ("arrays", ARRAY),
                       ("objects", OBJECT), ("logic", COMBINE)):
        if group.intersection(schema):
            rules.add("schema." + key)
    for key, arg in schema.items():
        if key in ("type", "bsonType"):
            choices = [arg] if type(arg) is str else arg
            names(choices)
            if key == "type":
                if "integer" in choices:
                    raise Invalid("schema.integer")
                valid(set(choices) <= JSON)
                rules.add("schema.json_type")
            else:
                require(set(choices) <= set(TYPES.values()) | {"number"}, "known BSON aliases")
                rules.add("schema.bson_type")
        elif key in ("title", "description"):
            valid(type(arg) is str)
            rules.add("schema.annotation")
        elif key == "enum":
            valid(type(arg) is list and arg)
            for i, member in enumerate(arg):
                scalar(member)
                valid(not any(equals(prior, member) for prior in arg[:i]))
            rules.add("schema.enum")
        elif key in ("minItems", "maxItems", "minLength", "maxLength", "minProperties", "maxProperties"):
            require(type(arg) is int, "integral schema bound")
            valid(arg >= 0)
        elif key in ("exclusiveMinimum", "exclusiveMaximum"):
            valid(type(arg) is bool and key[9:].lower() in schema)
        elif key in NUMERIC:
            valid(type(arg) in NUMBERS)
            bound(arg)
            if key == "multipleOf":
                valid(arg > 0)
        elif key == "uniqueItems":
            valid(type(arg) is bool)
        elif key == "required":
            names(arg)
        elif key in ("additionalItems", "additionalProperties"):
            if type(arg) is not bool:
                validate(arg, rules)
        elif key == "not" or key == "items" and type(arg) is dict:
            validate(arg, rules)
        elif key in ("anyOf", "allOf", "oneOf", "items"):
            valid(type(arg) is list and arg)
            for sub in arg:
                validate(sub, rules)
        elif key == "pattern":
            valid(type(arg) is str)
            patterns.compile_pattern(arg, "", 0)
        else:
            require(key in ("properties", "patternProperties", "dependencies"), "schema map")
            valid(type(arg) is dict)
            for prop, sub in arg.items():
                require(type(prop) is str, "schema key")
                if key == "patternProperties":
                    patterns.compile_pattern(prop, "", 0)
                if key == "dependencies" and type(sub) is list:
                    names(sub)
                else:
                    validate(sub, rules)


def fits(value, choices):
    name = TYPES.get(type(value))
    require(name is not None, "known BSON instance")
    return any(name == alias or alias == "number" and type(value) in (*NUMBERS, Decimal128)
               or alias == "boolean" and type(value) is bool
               for alias in ([choices] if type(choices) is str else choices))


def numeric(spec, item):
    x = bound(item)
    if "minimum" in spec:
        low = bound(spec["minimum"])
        if x < low or x == low and spec.get("exclusiveMinimum"):
            return False
    if "maximum" in spec:
        high = bound(spec["maximum"])
        if x > high or x == high and spec.get("exclusiveMaximum"):
            return False
    return "multipleOf" not in spec or x % bound(spec["multipleOf"]) == 0


def length(spec, suffix, item):
    n = len(item)
    return spec.get("min" + suffix, 0) <= n <= spec.get("max" + suffix, n)


def array(spec, items):
    if not length(spec, "Items", items):
        return False
    if spec.get("uniqueItems"):
        for i, v in enumerate(items):
            scalar(v)
            if any(equals(v, other) for other in items[:i]):
                return False
    schemas = spec.get("items", {})
    if type(schemas) is dict:
        return all(matches(schemas, item) for item in items)
    other = spec.get("additionalItems", True)
    return all(matches(schemas[i] if i < len(schemas) else other, v) for i, v in enumerate(items))


def search(pattern, text):
    return next(patterns.scan(text, pattern, ""), None) is not None


def document(spec, doc):
    if not length(spec, "Properties", doc) or set(spec.get("required", ())) - doc.keys():
        return False
    for key, condition in spec.get("dependencies", {}).items():
        if key in doc:
            if type(condition) is list:
                if set(condition) - doc.keys():
                    return False
            elif not matches(condition, doc):
                return False
    fixed = spec.get("properties", {})
    for key, child in doc.items():
        targets = [fixed[key]] if key in fixed else []
        targets.extend(sub for p, sub in spec.get("patternProperties", {}).items() if search(p, key))
        if not all(matches(condition, child) for condition in targets or [spec.get("additionalProperties", True)]):
            return False
    return True


def matches(spec, item):
    if type(spec) is bool:  # additionalProperties or additionalItems
        return spec
    if not spec:
        return True
    for key in ("type", "bsonType"):
        if key in spec and not fits(item, spec[key]):
            return False
    if "enum" in spec and not any(equals(scalar(item), v) for v in spec["enum"]):
        return False
    if "not" in spec and matches(spec["not"], item):
        return False
    for op in ("allOf", "anyOf", "oneOf"):
        if op in spec:
            hits = sum(matches(sub, item) for sub in spec[op])
            if (op == "oneOf" and hits != 1 or op == "allOf" and hits != len(spec[op])
                    or op == "anyOf" and hits == 0):
                return False
    if type(item) is str:
        return length(spec, "Length", item) and ("pattern" not in spec or search(spec["pattern"], item))
    if type(item) in (*NUMBERS, Decimal128) and NUMERIC.intersection(spec):
        return numeric(spec, item)
    if type(item) is list and ARRAY.intersection(spec):
        return array(spec, item)
    if type(item) is dict and OBJECT.intersection(spec):
        return document(spec, item)
    return True


def compile_schema(spec, rules):
    obligations = {"schema.match"}
    validate(spec, obligations)
    rules.update(obligations)
    return lambda item: matches(spec, item)
