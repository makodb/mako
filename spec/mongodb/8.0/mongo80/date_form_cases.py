"""Create dates, convert parts and round-trip exact text layouts."""

from . import objectid_seconds
from .aggregate_cases import run
from .array_cases import project
from .calendar import Civil
from .calendar_cases import identifiers, offsets, samples, stamps
from .client import Client
from .conversion_cases import docs
from .date_forms import DEFAULT
from .terms import Long


def build(**options):
    return {"$dateFromParts": options}


def parse(text="$v", **options):
    return {"$dateFromString": {"dateString": text, **options}}


def render(**options):
    return {"$dateToString": {"date": "$v", **options}}


def parts(**options):
    return project(calendar={"$dateToParts": {"date": "$v", **options}},
                   iso={"$dateToParts": {"date": "$v", "iso8601": True, **options}})


def spelling(zone):
    return project(date=render(format="%Y-%m-%d %H:%M:%S.%L %%", timezone=zone),
                   iso=render(format="%G-W%V-%u:%j/%U/%w", timezone=zone),
                   names=render(format="%b %B", timezone=zone),
                   offset=render(format="%z %Z", timezone=zone))


def winter():
    return docs(Civil(1975, 1, 21, 0, 31, 22).instant(), Civil(2017, 1, 1, 1, 29, 9, 123).instant(),
                Civil(2017, 2, 8, 17, 10, 40, 787).instant())


def carries():
    return project(first=build(year="$v"), iso=build(isoWeekYear="$v"),
                   leap=build(year="$v", month=3, day=0), early=build(year="$v", month=0),
                   late=build(year="$v", month=14), before=build(year="$v", millisecond=-1),
                   after=build(year="$v", month=12, day=31, hour=24, minute=60, second=60, millisecond=1001),
                   week=build(isoWeekYear="$v", isoWeek=0, isoDayOfWeek=7),
                   plus=build(isoWeekYear="$v", isoWeek=54, isoDayOfWeek=8, timezone="+04:45"))


def local_text():
    return docs("2017-02-08T12:10:40.787", "2017-02-08", "oct 20 2020", "1969-12-31T23:59:59.999")


def histories():
    yield run("civil_build", docs(1900, 1999, Long(2000), 2017, 2020, 2021), [carries()])
    yield run("civil_years", docs(1, 9999), [project(first=build(year="$v"), iso=build(isoWeekYear="$v"))])
    yield run("civil_zone", offsets(), [project(start=build(year=1970, timezone="$zone")),
                                        parts(timezone="$zone"), spelling("$zone")])
    for key in ("year", "isoWeekYear"):
        yield run("civil_bad_" + key, docs(0), [project(result=build(**{key: n})) for n in ("$v", 10000)])
    yield run("civil_family", docs(1), [project(result=build(**opts)) for opts in
              ({"year": 2017, "isoWeek": 2}, {"isoWeekYear": 2017, "month": 1}, {"day": 2},
               {"isoWeekYear": 2017, "year": 2017})])
    yield run("civil_parts", samples(), [parts(), parts(timezone="-03:30"), parts(timezone="+05")])
    yield run("civil_stamp", stamps(), [parts(), project(date=render())])
    yield run("civil_id", identifiers(0, 0x7fffffff), [parts(), project(date=render())])
    for name, pipeline in (("parts", parts()), ("format", project(date=render()))):
        yield objectid_seconds.wire("civil_id_" + name, identifiers(0x80000000, 0xffffffff), pipeline)
    yield run("winter", winter(), [parts(timezone="America/New_York"), spelling("America/New_York"),
                                    spelling("+04:30"), project(local=render(timezone="America/New_York"))])
    yield run("spelling", samples(), [spelling("UTC"), spelling("-05:30"), spelling("+04:45")])
    yield run("date_roundtrip", samples(), [
        project(utc=render(), explicit=render(timezone="UTC"), local=render(timezone="+03:30")),
        project(utc=parse(render(), format=DEFAULT + "Z"),
                local=parse(render(timezone="-0300"), timezone="-0300", format=DEFAULT))])
    yield run("parsed_local", local_text(), [project(utc=parse(), eastern=parse(timezone="+03"))])
    yield run("parsed_format", docs("06-07-2018", "02-03-2016"), [
        project(month=parse(format="%m-%d-%Y"), day=parse(format="%d-%m-%Y"))])
    yield run("parsed_null", [{"_id": 1}, {"_id": 2, "v": None}], [
        project(raw=parse(), plain=render(), fallback=parse(onNull="$_id", onError=False),
                text=render(onNull="absent"))])
    yield run("parsed_zulu", docs("2017-02-08T12:10:40.787Z"), [project(utc=parse()),
              project(fail=parse(timezone="-05"))])
    yield run("parsed_failure", docs("2017-02-08T12:10:40.787", "20177-02-09T03:35:02.055"), [
        project(local=parse(timezone="America/New_York", onError="$v"), utc=parse(onError="$_id")),
        project(fail=parse())])


def clients():
    c = Client("civil_dates")
    c.insert(samples(), many=True)
    c.aggregate(parts(), batchSize=2)
    c.aggregate(spelling("+04:30"), wrapped=True)
    c.aggregate(project(utc=parse(render())))
    yield c.finish()
    c = Client("civil_carry")
    c.insert(docs(1900, 2000, 2021), many=True)
    c.aggregate(carries(), batchSize=2)
    yield c.finish()
    c = Client("civil_parse")
    c.insert(local_text(), many=True)
    c.aggregate(project(date=parse()), batchSize=3)
    yield c.finish()
