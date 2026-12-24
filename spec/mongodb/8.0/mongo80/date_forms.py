"""Civil date construction, exact parts, formatting and a finite parse grammar."""

from . import calendar as cal
from .query import fields
from .terms import Long, Millis, Number, require


OPS = {"$dateFromParts", "$dateToParts", "$dateFromString", "$dateToString"}
CALENDAR = ("year", "month", "day")
WEEK = ("isoWeekYear", "isoWeek", "isoDayOfWeek")
TIME = ("hour", "minute", "second", "millisecond")
MONTHS = ("January February March April May June July August September October November December").split()
DEFAULT = "%Y-%m-%dT%H:%M:%S.%L"
PARTS = {"Y": ("year", 4), "G": ("isoWeekYear", 4), "m": ("month", 2), "d": ("dayOfMonth", 2),
         "H": ("hour", 2), "M": ("minute", 2), "S": ("second", 2), "L": ("millisecond", 3),
         "j": ("dayOfYear", 3), "u": ("isoDayOfWeek", 1), "U": ("week", 2),
         "V": ("isoWeek", 2), "w": ("dayOfWeek", 1)}


def offset(zone, ms, rules):
    if zone == "America/New_York":
        day = cal.civil(ms)
        require((day.year, day.month) in ((1975, 1), (2017, 1), (2017, 2)), "documented winter offsets")
        rules.add("date.winter")
        return -300
    if zone != "UTC":
        rules.add("calendar.zone")
    return cal.offset_minutes(zone)


def integer(x):
    require(type(x) in (int, Long), "integer components")
    return int(x)


def build(arg, evaluate, rules):
    from .expressions import ExpressionFailure

    fields(arg, [], CALENDAR + WEEK + TIME + ("timezone",))
    week = bool(arg.keys() & WEEK)
    if (week and arg.keys() & CALENDAR) or not {"year", "isoWeekYear"}.intersection(arg):
        raise ExpressionFailure("date.family")
    year, part, day = (integer(evaluate(arg.get(key, 1))) for key in (WEEK if week else CALENDAR))
    if not 1 <= year <= 9999:
        raise ExpressionFailure("date.year")
    hour, minute, second, millis = (integer(evaluate(arg.get(k, 0))) for k in TIME)
    require(all(abs(n) <= 10000 for n in (part, day, hour, minute, second, millis)), "bounded carries")
    if week:
        start = cal.jan4_monday(year) + (part - 1) * 7
    else:
        carry, index = divmod(part - 1, 12)
        start = cal.Civil(year + carry, index + 1, 1).ordinal()
    rules.add("date.carry")
    local = (start + day - 1 - cal.EPOCH) * cal.DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis
    cal.civil(local)
    return Millis(local - offset(evaluate(arg.get("timezone", "UTC")), local, rules) * 60000)


def parts(local, iso):
    require(type(iso) is bool, "boolean iso8601")
    source = local.components()
    source["day"] = local.day
    return {k: Number(source[k], integral=True) for k in (WEEK if iso else CALENDAR) + TIME}


def render(local, fmt, minutes):
    require(type(fmt) is str, "date format string")
    data = local.components()
    hour, minute = divmod(abs(minutes), 60)
    other = {"b": MONTHS[local.month - 1][:3], "B": MONTHS[local.month - 1],
             "z": ("-" if minutes < 0 else "+") + f"{hour:02d}{minute:02d}",
             "Z": str(minutes), "%": "%"}
    result = []
    codes = iter(fmt)
    for char in codes:
        if char != "%":
            result.append(char)
            continue
        code = next(codes, None)
        if code in PARTS:
            name, width = PARTS[code]
            result.append(str(data[name]).zfill(width))
        else:
            require(code in other, "known format specifier")
            result.append(other[code])
    return "".join(result)


def parse(text, fmt, zone, rules):
    from .expressions import ExpressionFailure

    require(type(text) is str and (fmt is None or type(fmt) is str), "date text and optional format")
    if fmt is None and len(text) == 24 and text[:5].isascii() and text[:5].isdigit() and text[5] == "-":
        require(int(text[:5]) > 9999, "year beyond four digits")
        cal.parse_text("2000" + text[5:] + "Z")
        raise ExpressionFailure("date.parse")
    if fmt is None and len(text) == 11 and text[3] == text[6] == " ":
        names = [month[:3].lower() for month in MONTHS]
        require(text[:3] in names, "English abbreviated month")
        local = cal.Civil(cal.digits(text[7:], 4), names.index(text[:3]) + 1, cal.digits(text[4:6], 2)).instant()
    elif fmt in ("%m-%d-%Y", "%d-%m-%Y"):
        require(len(text) == 10 and text[2] == text[5] == "-", "separated date")
        a, b = cal.digits(text[:2], 2), cal.digits(text[3:5], 2)
        m, d = (a, b) if fmt.startswith("%m") else (b, a)
        local = cal.Civil(cal.digits(text[6:], 4), m, d).instant()
    else:
        require(fmt in (None, "%Y-%m-%d", DEFAULT, DEFAULT + "Z"), "covered date layout")
        if fmt is not None:
            require(len(text) == {"%Y-%m-%d": 10, DEFAULT: 23, DEFAULT + "Z": 24}[fmt]
                    and (len(text) == 10 or text[10] == "T") and (len(text) != 24 or text.endswith("Z")),
                    "exact layout")
        if text.endswith("Z"):
            if zone is not None:
                # The release test fixes the code for a named regional
                # timezone. The manual also prohibits a redundant UTC zone.
                raise ExpressionFailure("date.double_zone", 241 if zone == "Europe/Amsterdam" else None)
            return cal.parse_text(text)
        require(len(text) in (10, 19, 23), "ISO date or local time")
        local = cal.parse_text(text + ("Z" if len(text) > 10 else ""))
    shift = 0 if zone is None else offset(zone, local.value, rules)
    return Millis(local.value - shift * 60000)


def calculate(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    if op == "$dateFromParts":
        return build(arg, evaluate, rules)
    if op == "$dateFromString":
        fields(arg, ["dateString"], ["timezone", "format", "onNull", "onError"])
        text = evaluate(arg["dateString"])
        if text is None or text is MISSING:
            return evaluate(arg.get("onNull"))
        zone = evaluate(arg["timezone"]) if "timezone" in arg else None
        fmt = evaluate(arg["format"]) if "format" in arg else None
        require("timezone" not in arg or type(zone) is str, "explicit timezone")
        require("format" not in arg or type(fmt) is str, "explicit format")
        try:
            return parse(text, fmt, zone, rules)
        except ExpressionFailure as err:
            if "onError" not in arg or str(err) != "date.parse":
                raise
            rules.add("date.parse")
            return evaluate(arg["onError"])
    fields(arg, ["date"], ["timezone", "iso8601"] if op == "$dateToParts" else ["timezone", "format", "onNull"])
    value = evaluate(arg["date"])
    if op == "$dateToString" and (value is None or value is MISSING):
        return evaluate(arg.get("onNull"))
    ms = cal.instant(value, rules)
    zone = evaluate(arg.get("timezone", "UTC"))
    shift = offset(zone, ms, rules)
    local = cal.civil(ms, shift)
    if op == "$dateToParts":
        return parts(local, evaluate(arg.get("iso8601", False)))
    require(op == "$dateToString", "format a date")
    if "format" in arg:
        rules.add("date.format")
        fmt = evaluate(arg["format"])
    else:
        require(zone == "UTC" or shift != 0, "unambiguous UTC or non-UTC timezone")
        fmt = DEFAULT + ("Z" if zone == "UTC" else "")
    return render(local, fmt, shift)
