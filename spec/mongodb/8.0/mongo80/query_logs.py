"""Diagnostic events for two sampled shapes, checked against the buffer and the private file."""

from dataclasses import dataclass
from json import loads

from . import query_stats, query_telemetry as stats
from .log_records import _fields, valid_fields
from .placement import cursor
from .routing import WIRE, admin
from .terms import (Bag, Bind, Contains, History, Kind, LogEntries, Long, NamespaceIn, Number, Ref, Step,
                    Violation, ok, require)


RULE = "statslive.diagnostic"
DB, COLL = "statistics_private_database", "statistics_private_collection"
COMPONENT = "queryStats"
SHAPES = (("privateNumberField", 904318272, "?number"), ("privateStringField", "private-value-723849", "?string"))
ROW = {"_id": 1, **{name: value for name, value, _ in SHAPES}}
INVOKE, OUTPUT, FINISH = 7808300, 7808301, 7808302
IDS = (INVOKE, OUTPUT, FINISH)
REDACTED = {"transformIdentifiers": {"algorithm": "hmac-sha-256", "hmacKey": "###"}}


@dataclass(frozen=True)
class Observe(Step):
    level: int = 0
    transform: bool = False

    def __post_init__(self):
        require(type(self.level) is int and self.level in (0, 1, 3)
                and type(self.transform) is bool, "fixed query statistics logging mode")

    def expected(self):
        if self.level == 0:
            return ()
        if self.level == 3 and self.transform:
            return (INVOKE, OUTPUT, OUTPUT, FINISH)
        return (INVOKE,)


def select(lines, *, buffer):
    """A truncated buffer entry is usable only if the complete record starts the same way."""
    selected = []
    for line in lines:
        if type(line) is not str:
            raise Violation("non-text statistics log entry")
        try:
            record = loads(line, object_pairs_hook=_fields)
        except (ValueError, RecursionError):
            if buffer and len(line.encode("utf-8")) >= 1024 and line.startswith('{"t":'):
                # The complete record must still pass strict decoding and match
                # this prefix. Never infer the missing part from the buffer.
                selected.append((line, None))
                continue
            raise Violation("incomplete statistics log record") from None
        if not valid_fields(record):
            raise Violation("unstructured statistics log entry")
        selected.append((line, record))
    return selected


def verify(step, buffer, file):
    """Public getLog may truncate. Redaction checks always use complete local records."""
    if type(step) is not Observe or step.command != "getLog":
        raise ValueError("unregistered query statistics observation")
    if not 0 < len(buffer) < 1024:
        raise Violation("incomplete private logging window")
    try:
        lines = file.decode("utf-8").splitlines()
    except UnicodeError:
        raise Violation("invalid statistics log encoding") from None
    whole = select(lines, buffer=False)
    public = select(buffer, buffer=True)
    ids = []
    public_records = []
    for line, record in public:
        if record is None:
            hits = [r for original, r in whole if original.startswith(line)]
            if len(hits) != 1:
                raise Violation("ambiguous truncated statistics log record")
            record, = hits
        if record["id"] in IDS:
            ids.append(record["id"])
            public_records.append(record)
            verify_invocation(step, record)
    if tuple(ids) != step.expected():
        raise Violation("incorrect query statistics buffer events")
    observed, shapes = [], []
    masked = [DB, COLL, stats.KEY_TEXT]
    for field, value, _ in SHAPES:
        masked.extend([field, str(value)])
    for text, record in whole:
        ident = record["id"]
        if ident not in IDS:
            continue
        if len(observed) >= len(public_records) or record != public_records[len(observed)]:
            raise Violation("file and buffer disagree on query statistics events")
        observed.append(ident)
        verify_invocation(step, record)
        if any(name in text for name in masked):
            raise Violation("unmasked data in a query statistics record")
        if ident != OUTPUT:
            continue
        attrs = record.get("attr")
        output = attrs.get("thisOutput") if type(attrs) is dict else None
        if (type(output) is not str or "truncated" in record or "key:" not in output
                or "queryShape" not in output or not all(stats.token(k) in output for k in (DB, COLL))):
            raise Violation("incomplete transformed query statistics output")
        found = [(field, marker) for field, _, marker in SHAPES
                 if stats.token(field) in output and marker in output]
        if len(found) != 1:
            raise Violation("missing or ambiguous transformed query shape")
        shapes.append(found[0][0])
    if tuple(observed) != step.expected():
        raise Violation("incorrect query statistics file events")
    required = [name for name, _, _ in SHAPES] if OUTPUT in step.expected() else []
    if sorted(shapes) != sorted(required):
        raise Violation("missing or repeated query statistics output")


def verify_invocation(step, record):
    if record["c"] != "QRYSTATS":
        raise Violation("incorrect query statistics component")
    if record["id"] == INVOKE:
        attrs = record.get("attr")
        if (record["s"] != "D1" or type(attrs) is not dict
                or attrs.get("commandSpec") != (REDACTED if step.transform else {})):
            raise Violation("incorrect or unredacted query statistics invocation")
    elif record["id"] == OUTPUT and record["s"] != "D3":
        raise Violation("incorrect query statistics output level")


def program(level, transform):
    name = "stats_logging_" + str(level) + ("_transformed" if transform else "_plain")
    intro, sampling, _ = stats.begin(name)
    setting = {COMPONENT: {"verbosity": level}}
    steps = [intro, sampling, admin("log.configure", {"setParameter": 1, "logComponentVerbosity": setting}, ok()),
             admin("statslive.component", {"getParameter": 1, "logComponentVerbosity": 1},
                   ok(logComponentVerbosity=Contains({COMPONENT: Contains({"verbosity": level})}))),
             stats.wire(DB, "log_input", {"insert": COLL, "documents": [ROW]}, ok(n=Number(1, True)))]
    token = stats.token if transform else str
    entries = []
    for field, value, marker in SHAPES:
        steps.append(stats.wire(DB, "log_input", {"find": COLL, "filter": {field: value}}, cursor([ROW], DB + "." + COLL)))
        shape = Contains({"cmdNs": {"db": token(DB), "coll": token(COLL)}, "command": "find",
                          "filter": {token(field): {"$eq": marker}}})
        key = Contains({"queryShape": shape, "client": Contains({"application": Contains({"name": name})})})
        metrics = Contains({"execCount": Long(1), "docsReturned": stats.distribution([1])})
        entries.append(Contains({"key": key, "metrics": metrics}))
    pipeline = [{"$queryStats": stats.OPTIONS if transform else {}}]
    cmd = query_stats.command(stages=pipeline)
    steps.append(admin("statslive.logged_shapes", cmd, cursor(Bag(entries), NamespaceIn("admin"))))
    size = Bind("sampledLines", Kind.NONNEGATIVE)
    expected = ok(totalLinesWritten=size, log=LogEntries(Ref(size.name)))
    steps.append(Observe((*WIRE, RULE), {"getLog": "global", "$db": "admin"}, expected,
                         level=level, transform=transform))
    return History(name, tuple(steps), stats.PROFILE)


def histories():
    return [program(level, enabled) for level in (0, 1, 3) for enabled in (False, True)]
