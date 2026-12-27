"""Finite date input layouts. Parsing and rendering have distinct field conventions."""

from . import calendar as cal
from .terms import Millis, require

# Minimum and maximum widths in the accepted input grammar.
WIDTHS = {"Y": (4, 4), "G": (1, 4), "d": (1, 2), "m": (1, 2), "H": (2, 2), "M": (2, 2),
          "S": (2, 2), "L": (1, 3), "V": (1, 2), "u": (1, 1), "j": (1, 3), "w": (1, 1),
          "U": (2, 2)}
ABBREVIATIONS = {"UTC": 0, "GMT": 0, "Z": 0, "CEST": 120, "EST": -300, "PDT": -420,
                 "A": 60, "L": 660, "P": -180}


def invalid(rule="date.layout_error"):
    from .expressions import ExpressionFailure
    raise ExpressionFailure(rule, 241)


def tokens(layout):
    from .expressions import ExpressionFailure

    require(layout.isascii() and len(layout) <= 96, "bounded ASCII date layout")
    cursor = iter(layout)
    for char in cursor:
        if char != "%":
            yield False, char
            continue
        code = next(cursor, None)
        if code is None:
            raise ExpressionFailure("date.unterminated", 18535)
        if code in ("n", "x"):
            raise ExpressionFailure("date.invalid_code", 18536)
        require(code in WIDTHS or code in "bBzZ%", "covered date input field")
        yield code != "%", code


def number(text, index, minimum, maximum):
    end = index
    while end < len(text) and end - index < maximum and text[end].isdigit():
        end += 1
    if end - index < minimum:
        invalid()
    return text[index:end], end


def scan(text, layout, names):
    parts = {}
    i = 0
    if not layout:
        invalid()
    for field, code in tuple(tokens(layout)):
        if not field:
            if code == "\0" or text[i:i + 1] != code:
                invalid()
            i += 1
            continue
        require(code not in parts, "distinct date input fields")
        if code in ("b", "B"):
            for k, name in enumerate(names, 1):
                token = name[:3] if code == "b" else name
                if text[i:i + len(token)].lower() == token.lower():
                    parts[code] = k
                    i += len(token)
                    break
            else:
                invalid()
        elif code in ("z", "Z"):
            if i == len(text) or text[i] not in "+-":
                invalid("date.offset_error")
            if code == "z":
                literal, end = number(text, i + 1, 4, 4)
                value = cal.offset_minutes(text[i] + literal)
            else:
                literal, end = number(text, i + 1, 1, 3)
                value = (-1 if text[i] == "-" else 1) * int(literal)
                require(abs(value) <= 840, "minute offset within fourteen hours")
            parts[code] = value
            i = end
        else:
            literal, i = number(text, i, *WIDTHS[code])
            parts[code] = int(literal.ljust(3, "0") if code == "L" else literal)
    if i != len(text):
        invalid()
    return parts


def midnight(parts, rules):
    iso = parts.keys() & {"G", "V", "u"}
    if iso:
        if "G" not in iso or parts.keys() & set("YjmdBbUw"):
            invalid("date.iso_error")
        year, week, day = parts["G"], parts.get("V", 1), parts.get("u", 1)
        require(1 <= year <= 9999, "year in the ISO calendar domain")
        if not 1 <= week <= 53 or not 1 <= day <= 7:
            invalid("date.iso_error")
        rules.add("date.parse_iso")
        return cal.jan4_monday(year) + (week - 1) * 7 + day - 1
    require("Y" in parts and 1 <= parts["Y"] <= 9999, "calendar year required")
    year = parts["Y"]
    if "j" in parts:
        require(parts.keys().isdisjoint("BbdmUw") and 1 <= parts["j"] <= 365, "unambiguous ordinal")
        rules.add("date.ordinal_input")
        # The 8.0.38 release explicitly tests that reading 302 renders 303.
        return cal.before(year) + parts["j"]
    if "U" in parts or "w" in parts:
        require("U" in parts and "w" in parts and parts.keys().isdisjoint("Bbdmj"),
                "Sunday week and weekday")
        start = cal.before(year)
        require(0 <= parts["U"] <= 53 and 0 <= parts["w"] <= 6, "Sunday fields")
        ordinal = start + (6 - start) % 7 + (parts["U"] - 1) * 7 + parts["w"]
        require(start <= ordinal < cal.before(year + 1), "Sunday week in the stated calendar year")
        rules.add("date.parse_sunday")
        return ordinal
    months = parts.keys() & {"m", "b", "B"}
    require(len(months) == 1 and "d" in parts, "complete civil day")
    month, = months
    if month != "m":
        rules.add("date.parse_month")
    return cal.Civil(year, parts[month], parts["d"]).ordinal()


def formatted(text, layout, names, rules):
    require(text.isascii() and len(text) <= 128, "bounded ASCII date string")
    parts = scan(text, layout, names)
    day = midnight(parts, rules)
    require(parts.keys().isdisjoint("HMSL") or parts.keys() >= set("HMS"), "complete clock")
    if "L" in parts:
        rules.add("date.fraction")
    clock = cal.Civil(1970, 1, 1, *(parts.get(c, 0) for c in "HMSL")).instant()
    local = Millis((day - cal.EPOCH) * cal.DAY + clock.value)
    require("z" not in parts or "Z" not in parts, "single explicit offset")
    shift = parts.get("z", parts.get("Z"))
    if shift is not None:
        rules.add("date.input_offset")
    rules.add("date.input_layout")
    return local, shift


def automatic(text, rules):
    """An ISO-like date with seconds, optional fractional part and optional offset."""
    require(text.isascii() and len(text) <= 64, "bounded ASCII date string")
    if len(text) == 10:
        return cal.parse_text(text), None
    require(len(text) >= 19 and text[16] in ":.", "date with seconds")
    stamp = text[:16] + ":" + text[17:19]
    rest = text[19:]
    if rest.startswith("."):
        digits, end = number(rest, 1, 1, 3)
        rest = rest[end:]
        stamp += "." + digits.ljust(3, "0")
        rules.add("date.fraction")
    local = cal.parse_text(stamp + "Z")
    if not rest:
        return local, None
    suffix = rest.removeprefix(" ")
    if suffix in ("America/New_York", "Europe/Amsterdam"):
        invalid("date.zone_in_text")
    if suffix in ABBREVIATIONS:
        if rest != "Z":
            rules.add("date.abbreviation")
        return local, ABBREVIATIONS[suffix]
    shift = cal.offset_minutes(suffix.removeprefix("GMT"))
    rules.add("date.input_offset")
    return local, shift
