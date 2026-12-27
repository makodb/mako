"""Manual cleanup when the failed operation still owns catalog metadata."""

from . import placement, routing
from .prerequisite import Observation, Program
from .terms import Bind, Contains, DifferentFrom, Kind, Number, OrderedDocument, Ref, Step, ok

NAME = "failed_reshard_metadata"
REQUIRED = "A failed redistribution across a primary change with retained metadata and no active recovery"
DB, TABLE = "sales", "orders"
NS = DB + "." + TABLE
ROWS = [{"_id": 1, "code": 10, "v": 11}, {"_id": 2, "code": 20, "v": 21}]
ORIGINAL = Ref("originalCollection", Kind.UUID)
INCIDENT = Ref("failedOperation", Kind.UUID)
PRIMARY = Ref("oldPrimary", Kind.NONEMPTY)
TEMP = Ref("temporaryNamespace", Kind.NONEMPTY)


def query(rule, db, table, predicate, rows, *, ordered=False):
    req = {"find": table, "filter": predicate}
    if ordered:
        req["sort"] = {"_id": 1}
    return Step((*routing.WIRE, rule), {**req, "$db": db}, placement.cursor(rows, db + "." + table))


def history():
    # This condition is stronger than the manual's general example. It
    # prevents an empty catalog or a quiesced retry record from earning credit.
    original = Observation(("residue.incident",), "source-before-reshard",
                           {"namespace": NS, "collection": TABLE, "db": DB},
                           {"uuid": Bind(ORIGINAL.name, ORIGINAL.kind), "key": OrderedDocument({"code": 1}),
                            "rows": ROWS, "writablePrimary": Bind(PRIMARY.name, PRIMARY.kind)})
    request = {"reshardCollection": NS, "key": {"v": 1}, "$db": "admin"}
    failure = Observation(("residue.incident",), "failed-reshard-after-election", request,
                          {"reply": Contains({"ok": Number(0), "code": Kind.POSITIVE, "errmsg": Kind.NONEMPTY}),
                           "writablePrimary": DifferentFrom(PRIMARY), "primaryChangedDuringOperation": True,
                           "recoveryActive": False, "controlsActive": False, "catalogEditedByFixture": False})
    before = Contains({"_id": NS, "key": OrderedDocument({"code": 1}), "uuid": ORIGINAL,
                       "reshardingFields": Contains({"state": "aborting",
                                                     "uuid": Bind(INCIDENT.name, INCIDENT.kind, fresh=True)})})
    after = Contains({"_id": NS, "key": OrderedDocument({"code": 1}), "uuid": ORIGINAL},
                     ("reshardingFields", "allowMigrations"))
    lookup = {"_id": NS}
    catalog = query("residue.remaining", "config", "collections", lookup, [before])
    active = {"ns": NS, "state": {"$ne": "quiesced"}}
    coordinator = Contains({"_id": INCIDENT, "ns": NS, "ui": ORIGINAL, "state": "aborting",
                            "tempNs": Bind(TEMP.name, TEMP.kind, fresh=True),
                            "abortReason": Contains({"code": Kind.POSITIVE})})
    failed = query("residue.remaining", "config", "reshardingOperations", active, [coordinator])
    clean = routing.admin("residue.clean", {"cleanupReshardCollection": NS}, ok())
    return Program(NAME, REQUIRED, (original, failure, catalog, failed, clean,
        query("residue.removed", "config", "collections", lookup, [after]),
        query("residue.removed", "config", "reshardingOperations", active, []),
        query("residue.removed", "config", "collections", {"_id": TEMP}, []),
        query("residue.source", DB, TABLE, {}, ROWS, ordered=True)))
