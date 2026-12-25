"""Finite string equivalence classes and numeric ordering from the 8.0 manual."""

from . import linguistic, numeric_strings
from .predicate import equals, predicate
from .terms import OneOf, require


def validate(spec):
    require(type(spec) is dict and type(spec.get("locale")) is str, "collation locale")
    if spec["locale"] == "simple":
        require(len(spec) == 1, "simple collation only")
    elif linguistic.enabled(spec):
        linguistic.profile(spec)
    elif spec["locale"] == "fr" or spec["locale"] == "en_US" and "strength" in spec:
        require(not spec.keys() - {"locale", "strength", "caseLevel"}, "strength and case level only")
        require(type(spec.get("strength")) is int and spec["strength"] in (1, 2, 3), "strength 1 to 3")
        require(type(spec.get("caseLevel", False)) is bool, "boolean case level")
    else:
        require(spec["locale"] == "en_US" and len(spec) == 2
                and type(spec.get("numericOrdering")) is bool, "numeric ordering on digit strings")
    return spec


def operation(options, default, rules):
    if "collation" in options:
        mode = validate(options["collation"])
        rules.add("collation.operation")
        if mode["locale"] == "simple":
            rules.add("collation.binary")
        return mode
    if default is not None:
        rules.add("collation.inherit")
    return default


def word_key(text, mode):
    """Equality only. These folded words do not encode a general sort order."""
    require(not linguistic.enabled(mode), "use the finite linguistic comparison for this profile")
    require("strength" in mode and mode["locale"] in ("fr", "en_US"), "word equality only")
    accents = "éÉ" if mode["locale"] == "fr" else ""
    require(text and all("A" <= ch <= "Z" or "a" <= ch <= "z" or ch in accents for ch in text),
            "finite accent alphabet")
    if mode["strength"] == 1:
        text = text.replace("é", "e").replace("É", "E")
    if mode["strength"] < 3 and not mode.get("caseLevel", False):
        text = text.lower()
    return text


def equivalent(left, right, mode):
    if not mode or mode["locale"] == "simple" or type(left) is not str or type(right) is not str:
        return equals(left, right)
    return word_key(left, mode) == word_key(right, mode)


def word_rules(mode, rules):
    require("strength" in mode, "word equality profile")
    rules.add("collation.strength" if mode["locale"] == "fr" else "collation.english")
    if mode.get("caseLevel"):
        rules.add("collation.case")


def representatives(items, mode, rules):
    """One observed value per disjoint class, in no specified order."""
    if not mode or mode["locale"] == "simple" or not any(type(v) is str for v in items):
        return list(dict.fromkeys(items))
    word_rules(mode, rules)
    rules.add("collation.distinct")
    groups = {}
    for value in dict.fromkeys(items):
        key = word_key(value, mode) if type(value) is str else value
        groups.setdefault(key, []).append(value)
    return [values[0] if len(values) == 1 else OneOf(tuple(values)) for values in groups.values()]


def element_match(condition, mode, rules):
    """One word inside an embedded document in the case-insensitive array example."""
    require(mode == {"locale": "en_US", "strength": 2} and type(condition) is dict
            and set(condition) == {"$elemMatch"}, "secondary-strength English element match")
    target = condition["$elemMatch"]
    require(type(target) is dict and len(target) == 1, "one word in the element")
    key, = target
    require(type(key) is str and key.isalpha() and type(target[key]) is str, "word equality")
    word_rules(mode, rules)
    rules.add("collation.array_match")
    return lambda item: type(item) is dict and equivalent(item.get(key), target[key], mode)


def matcher(selector, rules, mode, *, expression=None):
    if not mode or mode["locale"] == "simple":
        return predicate(selector, rules, expression=expression)
    if selector and "numericOrdering" in mode:
        return numeric_strings.matcher(selector, mode["numericOrdering"], rules)
    if selector and linguistic.enabled(mode):
        return linguistic.matcher(selector, mode, rules)
    if type(selector) is dict and any(type(v) is dict and "$elemMatch" in v for v in selector.values()):
        arrays = [k for k, v in selector.items() if type(v) is dict]
        require(len(arrays) == 1 and type(arrays[0]) is str and arrays[0].isalpha(), "one collated array predicate")
        field, = arrays
        element = element_match(selector[field], mode, rules)
        other = matcher({k: v for k, v in selector.items() if k != field}, rules, mode)
        return lambda row: (other(row) and type(row.get(field)) is list and any(map(element, row[field])))
    require(type(selector) is dict and all(type(field) is str and field and not field.startswith("$")
            and "." not in field and type(arg) in (str, int) for field, arg in selector.items()),
            "direct equality on scalar fields")
    if selector:
        word_rules(mode, rules)
    for arg in selector.values():
        equivalent(arg, arg, mode)

    def match(row):
        require(all(type(row.get(field)) in (str, int) for field in selector), "present scalar fields")
        return all(equivalent(row[field], arg, mode) for field, arg in selector.items())
    return match


def sort_key(text, mode):
    require(mode and mode["locale"] == "en_US" and "numericOrdering" in mode
            and type(text) is str and 0 < len(text) < 10
            and text.isascii() and text.isdigit() and str(int(text)) == text, "short decimal digit string")
    return int(text) if mode["numericOrdering"] else text
