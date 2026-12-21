"""The oplog event remains readable after its expiring pre-image has been removed."""

from dataclasses import replace

from .cluster_parameters import Catalog, IMAGES, WIRE
from .stream_images import ImageStream
from .streams import Images
from .terms import Bind, Contains, Kind, Number, Ref, Step, WallDelay, ok, require


LIFETIME = 4
COLLECTION = "system.preimages"


def storage(pending=False):
    cmd = {"collStats": COLLECTION, "$db": "config"}
    present = ok(ns="config." + COLLECTION, count=Number(1, True))
    if pending:
        return Step((*WIRE, "expiry.await"), cmd, ok(ns="config." + COLLECTION, count=Number(0, True)),
                    pending=present)
    return Step((*WIRE, "expiry.capture"), cmd, present)


def expired(s):
    require(s.handle is None and len(s.log) == 2 and s.index == len(s.log)
            and s.log[1].operation == "delete" and s.log[1].captured, "single retained delete image")
    s.model.steps.append(storage(pending=True))
    s.log[1] = replace(s.log[1], captured=False)


def status(seconds, *, done=False):
    require(type(seconds) is int and seconds > 0, "numeric image interval")
    job = {"timeElapsedMillis": Kind.NONNEGATIVE, "maxStartWallTimeMillis": Kind.NONNEGATIVE,
           "scannedInternalCollections": Kind.NONNEGATIVE}
    if done:
        job.update(totalPass=Bind("passes", Kind.POSITIVE), scannedCollections=Ref("passes"),
                   docsDeleted=Number(1, True), bytesDeleted=Kind.POSITIVE)
    else:
        job.update(totalPass=Kind.NONNEGATIVE, scannedCollections=Kind.NONNEGATIVE,
                   docsDeleted=Number(0, True), bytesDeleted=Number(0, True))
    stats = Contains({"expireAfterSeconds": Number(seconds, True), "purgingJob": Contains(job)})
    rule = "expiry.deleted" if done else "expiry.status"
    return Step((*WIRE, rule), {"serverStatus": 1, "$db": "admin"}, ok(changeStreamPreImages=stats))


def with_wall_time(step, wall_time):
    cursor = step.expect.fields["cursor"]
    event, = cursor.fields["nextBatch"]
    event = replace(event, fields={**event.fields, "wallTime": wall_time})
    cursor = replace(cursor, fields={**cursor.fields, "nextBatch": [event]})
    return replace(step, expect=ok(cursor=cursor))


def observe():
    s = ImageStream("retained", Images(before="whenAvailable"), capture=True)
    steps, catalog = s.model.steps, Catalog()
    steps.extend([catalog.set({IMAGES: LIFETIME}), catalog.get(IMAGES)])
    s.write("insert", 1, {"value": "before"})
    s.open()
    s.write("delete", 1)
    _, stamp = s.next()
    steps[-1] = with_wall_time(steps[-1], Bind("deleted_at", Kind.WALL_TIME))
    s.close()
    steps.append(storage())
    expired(s)
    steps.append(Step((*WIRE, "expiry.elapsed"), {"hello": 1, "$db": "admin"},
                      ok(localTime=WallDelay(Ref("deleted_at", Kind.WALL_TIME), LIFETIME * 1000))))
    s.open(startAtOperationTime=stamp)
    s.next()
    steps[-1] = with_wall_time(steps[-1], Ref("deleted_at", Kind.WALL_TIME))
    s.close()
    s.images = Images(before="required")
    s.open(startAtOperationTime=stamp)
    s.unavailable()
    steps.append(status(LIFETIME, done=True))
    steps.extend([catalog.set({IMAGES: "off"}), catalog.get(IMAGES)])
    return s.finish()


def metrics():
    s = ImageStream("expiry_settings", Images(), capture=True)
    catalog = Catalog()
    for seconds in (100, 3600):
        s.model.steps.extend([catalog.set({IMAGES: seconds}), catalog.get(IMAGES), status(seconds)])
    return s.finish()


def histories():
    yield metrics()
    yield observe()
