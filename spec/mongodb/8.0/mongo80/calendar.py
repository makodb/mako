"""Gregorian calendar, UTC epoch milliseconds and fixed minute offsets."""

from dataclasses import dataclass

from .query import fields
from .terms import Long, Millis, Number, ObjectId, Timestamp, require


DAY = 86_400_000
TIME = {"$hour", "$minute", "$second", "$millisecond"}
DATES = {"$year", "$month", "$dayOfMonth", "$dayOfYear", "$dayOfWeek", "$week"}
ISO = {"$isoDayOfWeek", "$isoWeek", "$isoWeekYear"}
CLOCK = {"$tsSecond", "$tsIncrement"}
OPS = TIME | DATES | ISO | CLOCK


def before(year):
    """Days in whole Gregorian years before January 1 of this year."""
    last = year - 1
    return last * 365 + last // 4 - last // 100 + last // 400


EPOCH = before(1970)


def months(year):
    leap = year % 4 == 0 and (year % 100 != 0 or year % 400 == 0)
    return (31, 29 if leap else 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)


def jan4_monday(year):
    day = before(year) + 3
    return day - day % 7


@dataclass(frozen=True)
class Civil:
    year: int
    month: int
    day: int
    hour: int = 0
    minute: int = 0
    second: int = 0
    millisecond: int = 0

    def ordinal(self):
        require(1 <= self.year <= 9999 and 1 <= self.month <= 12
                and 1 <= self.day <= months(self.year)[self.month - 1], "valid Gregorian day")
        return before(self.year) + sum(months(self.year)[:self.month - 1]) + self.day - 1

    def instant(self, offset=0):
        require(0 <= self.hour < 24 and 0 <= self.minute < 60 and 0 <= self.second < 60
                and 0 <= self.millisecond < 1000, "ordinary time of day")
        minutes = self.hour * 60 + self.minute - offset
        return Millis((self.ordinal() - EPOCH) * DAY + (minutes * 60 + self.second) * 1000 + self.millisecond)

    def components(self):
        # 0001-01-01 is Monday, ordinal zero.
        absolute = self.ordinal()
        yday = absolute - before(self.year)
        iso_year = self.year
        if absolute < jan4_monday(iso_year):
            iso_year -= 1
        elif absolute >= jan4_monday(iso_year + 1):
            iso_year += 1
        sunday = (absolute + 1) % 7
        return {"year": self.year, "month": self.month, "dayOfMonth": self.day, "dayOfYear": yday + 1,
                "dayOfWeek": sunday + 1, "week": (yday + 7 - sunday) // 7,
                "isoWeekYear": iso_year, "isoWeek": (absolute - jan4_monday(iso_year)) // 7 + 1,
                "isoDayOfWeek": absolute % 7 + 1, "hour": self.hour, "minute": self.minute,
                "second": self.second, "millisecond": self.millisecond}

    def utc_text(self):
        return (f"{self.year:04d}-{self.month:02d}-{self.day:02d}T{self.hour:02d}:"
                f"{self.minute:02d}:{self.second:02d}.{self.millisecond:03d}Z")


def civil(ms, offset=0):
    days, time = divmod(ms + offset * 60000, DAY)
    ordinal = days + EPOCH
    require(0 <= ordinal < before(10000), "four-digit calendar year")
    year, high = 1, 10000
    while year + 1 < high:
        mid = (year + high) // 2
        if before(mid) <= ordinal:
            year = mid
        else:
            high = mid
    day = ordinal - before(year)
    for month, count in enumerate(months(year), 1):
        if day < count:
            break
        day -= count
    minute, fraction = divmod(time, 60000)
    return Civil(year, month, day + 1, *divmod(minute, 60), *divmod(fraction, 1000))


BAD_ZONES = ("The moon", "xyz", "Jupiter", "123", "1234", "12345", "-123", "-1:23", "-12:3",
             "+123", "+12*34", "+1:23", "+12:3", "+0x4", "-0xa0")


def zone_argument(text, *, input_date=False):
    """Time zone names are distinct from suffixes in a date string."""
    from .expressions import ExpressionFailure
    if text in BAD_ZONES or (text == "Z" and not input_date):
        raise ExpressionFailure("calendar.zone_error", 40485)
    return offset_minutes(text)


def offset_minutes(text):
    if text in ("UTC", "GMT", "Z"):
        return 0
    require(type(text) is str and text.isascii() and len(text) in (3, 5, 6) and text[0] in "+-",
            "fixed UTC offset")
    if len(text) == 6:
        require(text[3] == ":", "offset separator")
        text = text[:3] + text[4:]
    require(text[1:].isdigit(), "numeric UTC offset")
    hours, minutes = int(text[1:3]), int(text[3:] or 0)
    require(hours <= 14 and minutes < 60 and hours * 60 + minutes <= 840, "bounded offset")
    return (1 if text[0] == "+" else -1) * (hours * 60 + minutes)


def digits(s, width):
    require(len(s) == width and s.isascii() and s.isdigit(), "fixed-width date digits")
    return int(s)


def parse_text(text):
    require(len(text) >= 10 and text[4] == text[7] == "-", "ISO calendar date")
    day = (digits(text[:4], 4), digits(text[5:7], 2), digits(text[8:10], 2))
    if len(text) == 10:
        return Civil(*day).instant()
    require(len(text) >= 20 and text[10] in "T " and text[13] == text[16] == ":", "ISO time")
    clock = (digits(text[11:13], 2), digits(text[14:16], 2), digits(text[17:19], 2))
    rest = text[19:]
    millis = 0
    if rest.startswith("."):
        millis = digits(rest[1:4], 3)
        rest = rest[4:]
    return Civil(*day, *clock, millis).instant(offset_minutes(rest.removeprefix(" ")))


def instant(value, rules):
    if type(value) is ObjectId:
        require(len(value.data) == 12, "twelve-byte identifier")
        rules.add("calendar.objectid")
        seconds = int.from_bytes(value.data[:4], "big")
        if seconds >= 2**31:
            rules.add("calendar.unsigned")
        return seconds * 1000
    rules.add("calendar.input")
    if type(value) is Timestamp:
        return (value.value >> 32) * 1000
    require(type(value) is Millis and -(2**63) <= value.value < 2**63, "date input")
    return value.value


def calculate(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure, MISSING

    if type(arg) is list:
        require(len(arg) == 1, "one date argument")
        arg = arg[0]
    if op in CLOCK:
        item = evaluate(arg)
        if item is None or item is MISSING:
            return None
        if type(item) is not Timestamp:
            require(type(item) in (str, Millis), "date or string rejection")
            raise ExpressionFailure("calendar.timestamp_error")
        return Long(item.value >> 32 if op == "$tsSecond" else item.value & 0xffffffff)
    require(op in DATES | ISO | TIME, "component extraction")
    offset = 0
    if type(arg) is dict and "date" in arg:
        fields(arg, ["date"], ["timezone"])
        if "timezone" in arg:
            offset = zone_argument(evaluate(arg["timezone"]))
            rules.add("calendar.zone")
        arg = arg["date"]
    item = evaluate(arg)
    if type(item) is str:
        raise ExpressionFailure("calendar.string")
    # The component pages give integer values and ranges without a BSON width.
    return Number(civil(instant(item, rules), offset).components()[op[1:]], integral=True)
