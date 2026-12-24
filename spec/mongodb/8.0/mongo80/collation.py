"""Finite string equivalence classes and numeric ordering from the 8.0 manual."""

from .predicate import equals, predicate
from .terms import require


def validate(spec):
    require(type(spec) is dict and type(spec.get("locale")) is str, "collation locale")
    if spec["locale"] == "simple":
        require(len(spec) == 1, "simple collation only")
    elif spec["locale"] == "fr":
        require(not spec.keys() - {"locale", "strength", "caseLevel"}, "French equality options")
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


def equivalent(left, right, mode):
    if not mode or mode["locale"] == "simple" or type(left) is not str or type(right) is not str:
        return equals(left, right)
    require(mode["locale"] == "fr", "French equality only")

    def key(text):
        # The worked example uses ASCII words plus precomposed e-acute.
        require(text and all("A" <= ch <= "Z" or "a" <= ch <= "z" or ch in "éÉ" for ch in text),
                "finite accent alphabet")
        if mode["strength"] == 1:
            text = text.replace("é", "e").replace("É", "E")
        if mode["strength"] < 3 and not mode.get("caseLevel", False):
            text = text.lower()
        return text
    return key(left) == key(right)


def matcher(selector, rules, mode, *, expression=None):
    if not mode or mode["locale"] == "simple":
        return predicate(selector, rules, expression=expression)
    require(type(selector) is dict and all(type(field) is str and field and not field.startswith("$")
            and "." not in field and type(arg) in (str, int) for field, arg in selector.items()),
            "direct equality on scalar fields")
    if selector:
        require(mode["locale"] == "fr", "French equality profile")
        rules.add("collation.strength")
        if mode.get("caseLevel"):
            rules.add("collation.case")
    for arg in selector.values():
        equivalent(arg, arg, mode)

    def match(row):
        require(all(type(row.get(field)) in (str, int) for field in selector), "present scalar fields")
        return all(equivalent(row[field], arg, mode) for field, arg in selector.items())
    return match


def sort_key(text, mode):
    require(mode and mode["locale"] == "en_US" and type(text) is str and 0 < len(text) < 10
            and text.isascii() and text.isdigit() and str(int(text)) == text, "short decimal digit string")
    return int(text) if mode["numericOrdering"] else text
