"""Observable log destinations on a private file-logging standalone."""

from dataclasses import dataclass, replace
from datetime import datetime, timezone

from .client import simple_commands
from .locks import admin
from .log_records import diagnostic_commands
from .terms import Bind, Contains, History, Kind, Long, Number, Ref, RotationEntries, Violation, fail, ok

RENAME = "log-rename"
REOPEN = "log-reopen"
MODES = {RENAME: "rename", REOPEN: "reopen"}
ACTIVE = "mongod.log"
ARCHIVE = ACTIVE + ".previous"
COMMENT = "private rotation checkpoint"


class MissingRecord(Violation):
    """The destination was verified independently of a diagnostic operation."""


class MissingComment(MissingRecord):
    """The file transition was verified, but the marker was absent."""


def readiness():
    return admin("server.ping", {"ping": 1}, ok())


@dataclass(frozen=True)
class Log:
    identity: tuple[int, int]
    content: bytes


@dataclass(frozen=True)
class Snapshot:
    files: dict[str, Log]
    instant: float


def verify(step, before, after):
    """Keep only the verdict. Neither logs nor paths become test fixtures."""
    original = before.files.get(ACTIVE)
    active = after.files.get(ACTIVE)
    if original is None or active is None:
        raise Violation("server log must exist under the configured name")
    if {"log.activity", "log.sequence", "option.rotation_files"}.intersection(step.rules):
        if (active.identity != original.identity
                or ("log.activity" in step.rules and len(active.content) <= len(original.content))
                or not active.content.startswith(original.content)):
            raise Violation("invalid activity in the active log")
        if ({k: v for k, v in before.files.items() if k != ACTIVE}
                != {k: v for k, v in after.files.items() if k != ACTIVE}):
            raise Violation("post-rotation activity changed the archive")
        return
    if not original.content or set(before.files) != {ACTIVE}:
        raise Violation("expected a private active server log before rotation")
    if {"log.isolate", "log.threshold", "log.preview"}.intersection(step.rules):
        if (set(after.files) != {ACTIVE} or active.identity != original.identity
                or not active.content.startswith(original.content)):
            raise Violation("the destination changed before rotation")
        if "log.preview" in step.rules and not diagnostic_commands(
                active.content[len(original.content):].splitlines(), (step.request,)):
            raise MissingRecord("expected a fresh diagnostic find record")
        return
    archives = set(after.files) - {ACTIVE}
    if len(archives) != 1 or active.identity == original.identity:
        raise Violation("expected one archive and a distinct active log")
    name = archives.pop()
    old = after.files[name]
    if old.identity != original.identity or not old.content.startswith(original.content):
        raise Violation("rotation did not preserve the original file")
    if "log.reopen" in step.rules:
        if name != ARCHIVE:
            raise Violation("external archive was replaced")
    else:
        suffix = name.removeprefix(ACTIVE + ".")
        if name == suffix:
            raise Violation("missing rotation timestamp")
        form = "%Y-%m-%dT%H-%M-%S"
        try:
            stamp = datetime.strptime(suffix, form).replace(tzinfo=timezone.utc)
        except ValueError as error:
            raise Violation("invalid rotation timestamp") from error
        if stamp.strftime(form) != suffix or not int(before.instant) <= stamp.timestamp() <= int(after.instant):
            raise Violation("archive timestamp outside the UTC rotation interval")
    if "log.diagnostic" in step.rules:
        if (not diagnostic_commands(old.content[len(original.content):].splitlines(), ())
                or not diagnostic_commands(active.content.splitlines(), (step.request,))):
            raise MissingRecord("expected one rotation command in the new file")
    elif "comment" in step.request:
        marker = step.request["comment"].encode()
        if marker not in old.content[len(original.content):] and marker not in active.content:
            raise MissingComment("rotation comment missing from server logs")


def schedule(profile, comment=True, *, both=False):
    rotate = admin("log." + MODES[profile], {"logRotate": "server"}, ok())
    if comment:
        rotate = replace(rotate, rules=(*rotate.rules, "log.comment"),
                         request={"logRotate": 1 if both else "server", "comment": COMMENT, "$db": "admin"})
    steps = []
    if profile == RENAME and comment and not both:
        wrong = admin("log.isolate", {"logRotate": "server"}, fail())
        steps += [replace(wrong, request={**wrong.request, "$db": "logging"}),
                  admin("log.isolate", {"logRotate": "unknown"}, fail())]
    steps.extend((rotate, admin("log.activity", {"ping": 1}, ok())))
    suffix = "-both" if both else "" if comment else "-plain"
    return History(profile + suffix, tuple(steps), profile)


def histories():
    return tuple(plan for profile in MODES for plan in
                 (schedule(profile, False), schedule(profile), schedule(profile, both=True)))


def client():
    command = admin("log.rename", {"logRotate": 1}, ok())
    return replace(simple_commands("rotate_all", "client.log_rotate", [command]), profile=RENAME)


TAG = 'rotation "sample" / Δ'


def diagnostic(profile, selector, tagged):
    name = f"{profile}-diagnostic-{selector}-" + ("tagged" if tagged else "plain")
    return recording(profile, selector, name, {"comment": TAG} if tagged else {})


def recording(profile, selector, name, annotation, *rules):
    """Expose command logging without changing the default rotation checks."""
    def settings(threshold):
        reply = ok(was=Number(0, True), slowms=Number(threshold, True), sampleRate=Number(1.0))
        return Contains(reply.fields, (*reply.absent, "filter", "note"))

    begin = admin("log.threshold", {"profile": 0, "slowms": -1, "sampleRate": 1.0}, settings(100))
    current = admin("log.threshold", {"profile": -1}, settings(-1))
    control = admin("log.preview", {"find": "rotation_control", "comment": TAG},
                    ok(cursor=Contains({"ns": "admin.rotation_control", "id": Long(0), "firstBatch": []})))
    request = {"logRotate": selector, **annotation}
    rotate = admin("log." + MODES[profile], request, ok())
    rotate = replace(rotate, rules=(*rotate.rules, "log.diagnostic", *rules))
    activity = admin("log.activity", {"ping": 1}, ok())
    size = Bind("rotationLines", Kind.NONNEGATIVE)
    sequence = RotationEntries(Ref(size.name), (control.request, rotate.request))
    records = admin("log.sequence", {"getLog": "global"}, ok(totalLinesWritten=size, log=sequence))
    return History(name, (begin, current, control, rotate, activity, records), profile)


def diagnostics():
    return tuple(diagnostic(profile, selector, tagged)
                 for profile in MODES for selector in ("server", 1) for tagged in (True, False))
