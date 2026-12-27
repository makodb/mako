"""Finite en_US comparisons of digit runs and the surrounding literal text."""

from .terms import require


# Fixed Nd blocks keep this independent of the host Unicode database.
ZEROES = (0x30, 0x660, 0xFF10)
LIMIT = 254
PLAIN = {"#", "-#", "#.#", "-#.#"}


def digit(char):
    for zero in ZEROES:
        if zero <= ord(char) < zero + 10:
            return chr(48 + ord(char) - zero)
    return None


def parse(text):
    """Preserve each literal separator, even when it looks like a numeric sign."""
    require(type(text) is str and text, "present numeric string")
    form, numbers = [], []
    i = 0
    while i < len(text):
        if digit(text[i]) is None:
            letter = text[i]
            require("a" <= letter <= "z" or letter in "+.-", "simple literal separator")
            form.append(letter)
            i += 1
        else:
            part = []
            while i < len(text) and (value := digit(text[i])) is not None:
                part.append(value)
                i += 1
            require(len(part) <= LIMIT or part[0] != "0", "no leading zero before a long run")
            form.append("#")
            numbers.append(tuple(int("".join(part[j:j + LIMIT])) for j in range(0, len(part), LIMIT)))
    require(numbers, "one or more runs of decimal digits")
    return "".join(form), tuple(numbers)


def keys(texts, enabled):
    """Compare fixed surrounding text, plus the manual's sign and decimal example."""
    require(type(enabled) is bool, "boolean numeric ordering")
    parsed = [parse(text) for text in texts]
    forms = {form for form, _ in parsed}
    require(len(forms) <= 1 or forms <= PLAIN, "unsupported relative locale weights")
    if not enabled:
        require(all(x.isascii() for x in texts), "ASCII lexical control")
        return list(texts)
    # For the mixed forms in the manual a hyphen precedes a digit.
    # An unsigned number comes before the same prefix with a fraction.
    return [(not form.startswith("-"), number) for form, number in parsed]


def members(value):
    if type(value) is not list:
        return [value]
    require(value and all(type(x) is str for x in value), "nonempty flat array of strings")
    return value


def extrema(values, ascending, enabled, rules):
    """Pick a key from the entire field, irrespective of which member matched."""
    groups = [members(value) for value in values]
    if any(type(value) is list for value in values):
        rules.add("collation.array_key")
    rules.add("collation.runs")
    ordered = iter(keys([s for row in groups for s in row], enabled))
    choose = min if ascending else max
    return [choose(next(ordered) for _ in row) for row in groups]


def matcher(selector, enabled, rules):
    require(type(selector) is dict and len(selector) == 1, "one numeric string selector")
    field, target = next(iter(selector.items()))
    require(type(field) is str and field and "." not in field and not field.startswith("$"),
            "one numeric string field")
    less = type(target) is dict
    if less:
        require(list(target) == ["$lt"], "strict numeric string upper bound")
        target = target["$lt"]
    keys([target], enabled)
    rules.add("collation.numeric_filter")

    def match(row):
        pivot, *actual = keys([target, *members(row.get(field))], enabled)
        return any(x < pivot for x in actual) if less else pivot in actual

    return match
