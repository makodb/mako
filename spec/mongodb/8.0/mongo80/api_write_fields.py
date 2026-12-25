"""One unstable write option per strict v1 trial, including OP_MSG sequences."""

from copy import deepcopy
from dataclasses import replace

from . import api_read_fields as reads, api_strict_fields as api, bulk, legacy_fields, placement
from .terms import Contains, History, Number, ok, require


SUITE = "strict-write-fields"
PREFIX = "api_write_field_"
TEST = "api.unstable_write"
CONTROL = "api.strict_write"
CLIENT = "client.strict_write"
SEQUENCES = {"insert": "documents", "update": "updates", "delete": "deletes", "bulkWrite": ("ops", "nsInfo")}
COMMON = {"collectionUUID": reads.UUID, "encryptionInformation": reads.ENCRYPTION, "bypassEmptyTsReplacement": False}
ROLES = "runtimeConstants.userRoles"
FIELDS = {
    "insert": COMMON,
    "delete": {**COMMON, "deletes[].sampleId": reads.UUID, "runtimeConstants": legacy_fields.CONSTANTS},
    "update": {**COMMON, "updates[].sort": {"_id": 1}, "updates[].sampleId": reads.UUID, ROLES: []},
    "findAndModify": {"sampleId": reads.UUID, "encryptionInformation": reads.ENCRYPTION,
                      "bypassEmptyTsReplacement": False, ROLES: []},
    "bulkWrite": {"ops[].sort": {"_id": 1}, "nsInfo[].collectionUUID": reads.UUID,
                  "nsInfo[].encryptionInformation": reads.ENCRYPTION, "bypassEmptyTsReplacement": False}}
START = {"_id": 1, "k": 7}
ADDED = {"_id": 2, "k": 9}
CHANGED = {"_id": 1, "k": 8}
INC = {"$inc": {"k": 1}}
KEY = {"_id": 1}
COLL = "items"


def operation(db, name, path):
    if name == "bulkWrite":
        # Sort belongs to the second item. A partial execution of the
        # first insert is visible on the immediate post-error read.
        model = bulk.Bulk(db, (COLL,))
        model.issue([{"insert": 0, "document": START}], sequences=False)
        model.issue([{"insert": 0, "document": ADDED},
                     {"update": 0, "filter": KEY, "updateMods": INC}], sequences=False)
        step = model.steps[-1]
        body = dict(step.request)
        target = body.pop("$db")
        return target, body, step.expect, [CHANGED, ADDED]
    body = {name: COLL}
    if name == "insert":
        body.update(documents=[ADDED])
        return db, body, ok(n=1), [START, ADDED]
    if name == "delete":
        body.update(deletes=[{"q": KEY, "limit": 1}])
        return db, body, ok(n=1), []
    if path == ROLES:
        body.update(runtimeConstants=legacy_fields.CONSTANTS)
    if name == "update":
        body.update(updates=[{"q": KEY, "u": INC}])
        return db, body, ok(n=1, nModified=1), [CHANGED]
    require(name == "findAndModify", "single document change")
    body.update(query=KEY, update=INC)
    last = Contains({"n": Number(1, True), "updatedExisting": True})
    return db, body, ok(value=START, lastErrorObject=last), [CHANGED]


def add(body, path, value):
    result = deepcopy(body)
    dest = result
    if "." in path:
        parent, path = path.split(".")
        if parent.endswith("[]"):
            dest = dest[parent[:-2]][-1]
        else:
            dest = dest[parent]
    require(path not in dest, "single additional write field")
    dest[path] = value
    return result


def history(name, path, *, driver, sequences=False):
    require(not sequences or name in SEQUENCES and not driver, "only direct OP_MSG supports these sequences")
    key = path.replace("[]", "").replace(".", "_")
    label = PREFIX + ("seq_" if sequences else "") + name + "_" + key
    db = ("c_" if driver else "w_") + label.lower()
    target, body, expected, after = operation(db, name, path)
    seed = api.command(CONTROL, db, {"insert": COLL, "documents": [START]}, ok(n=1))
    trial = api.excluded(TEST, target, add(body, path, FIELDS[name][path]))
    positive = api.command(CONTROL, target, body, expected)
    if sequences:
        encoding = "bulk.sequences" if name == "bulkWrite" else "wire.sequence"
        trial = replace(trial, sequence=SEQUENCES[name], rules=(*trial.rules, encoding))
        positive = replace(positive, sequence=SEQUENCES[name], rules=(*positive.rules, encoding))

    def read(rows):
        query = {"find": COLL, "sort": KEY}
        return api.command(CONTROL, db, query, placement.cursor(rows, db + "." + COLL))

    plan = History(label, (seed, trial, read([START]), positive, read(after)))
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for name, fields in FIELDS.items():
        for path in fields:
            yield history(name, path, driver=driver)
            if name in SEQUENCES and not driver:
                yield history(name, path, driver=False, sequences=True)


def independent(plan, index):
    # All writes and both reads have fixed literals. Require the expected
    # state after each even when the earlier write unexpectedly succeeded.
    first = 3 if plan.name.startswith("driver-") else 2
    return first <= index < len(plan.steps)
