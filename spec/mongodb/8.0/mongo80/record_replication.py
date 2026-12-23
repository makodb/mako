"""Physical identity witnesses on a feature-enabled private three-voter replica."""

from . import catalog_storage, replica, voters
from .placement import cursor
from .terms import Bind, Contains, History, Kind, RecordBatch, Ref, ok


SUITE = "record-replication"
NAME = "voter_record_ids"
COLL = "record_identity"
NS = voters.DB + "." + COLL
COUNT = 500
WC = {"w": 3, "wtimeout": 15000}


def observe(role, command, rows, *, oplog=False):
    opts = {} if role == "primary" else {"$readPreference": {"mode": "secondary"}}
    ns = "local.oplog.rs" if oplog else NS
    rule = "records.oplog" if oplog else "records.same"
    req = {**command, **opts, "$db": "local" if oplog else voters.DB}
    return voters.MemberStep((*voters.WIRE, rule), req, cursor(rows, ns), via=role)


def entries(op, *, after=False):
    query = {"ns": NS, "op": op, ("o2._id" if op == "u" else "o._id"): -2 if after else -1}
    base = {"op": op, "ns": NS}
    row = Contains(base, ("rid",)) if after else Contains({**base, "rid": Ref("single", Kind.INT64)})
    return [observe(role, {"find": "oplog.rs", "filter": query}, [row], oplog=True) for role in voters.ROLES]


def history():
    def change(cmd, reply):
        return voters.MemberStep((*voters.WIRE, "records.change"),
                                 {**cmd, "writeConcern": WC, "$db": voters.DB}, reply)

    flag = catalog_storage.flag(True)
    first = {"_id": -1, "v": 1}
    updated = {"_id": -1, "v": 2}
    steps = [voters.MemberStep(flag.rules, flag.request, flag.expect, via=role) for role in voters.ROLES]
    steps.extend([change({"create": COLL, catalog_storage.FIELD: True}, ok()),
                  voters.write([first], collection=COLL)])
    for role in voters.ROLES:
        identity = Bind("single", Kind.INT64) if role == "primary" else Ref("single", Kind.INT64)
        steps.append(observe(role, {"find": COLL, "showRecordId": True}, [{**first, "$recordId": identity}]))
    steps.extend(entries("i"))
    update = {"q": {"_id": -1}, "u": {"$set": {"v": 2}}}
    steps.append(change({"update": COLL, "updates": [update]}, ok(n=1, nModified=1)))
    steps.extend(entries("u"))
    for role in voters.ROLES:
        steps.append(observe(role, {"find": COLL, "showRecordId": True},
                             [{**updated, "$recordId": Ref("single", Kind.INT64)}]))
    steps.append(change({"delete": COLL, "deletes": [{"q": {"_id": -1}, "limit": 1}]}, ok(n=1)))
    steps.extend(entries("d"))
    steps.extend(voters.read(role, [], collection=COLL) for role in voters.ROLES)
    # A single insert can get the same number by coincidence. Check
    # the complete mapping again after parallel batch application.
    rows = [{"_id": i} for i in range(COUNT)]
    steps.append(voters.write(rows, collection=COLL))
    for role in voters.ROLES:
        scan = {"find": COLL, "sort": {"_id": 1}, "batchSize": COUNT + 1, "showRecordId": True}
        records = Bind("many", RecordBatch(COUNT)) if role == "primary" else Ref("many")
        steps.append(observe(role, scan, records))
    steps.append(change({"collMod": COLL, catalog_storage.FIELD: False}, ok()))
    for role in voters.ROLES:
        opts = {} if role == "primary" else {"$readPreference": {"mode": "secondary"}}
        request = {"listCollections": 1, "filter": {"name": COLL}, **opts, "$db": voters.DB}
        entry = Contains({"name": COLL, "options": Contains({}, (catalog_storage.FIELD,))})
        steps.append(voters.MemberStep((*voters.WIRE, "records.change"), request, cursor([entry]), via=role))
    steps.append(voters.write([{"_id": -2}], collection=COLL))
    steps.extend(entries("i", after=True))
    return History(NAME, tuple(steps), replica.VOTERS)
