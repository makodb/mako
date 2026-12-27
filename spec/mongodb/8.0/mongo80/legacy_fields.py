"""Release declarations shared by reads, legacy variables and writes."""

from dataclasses import dataclass, field

from . import replica
from .placement import cursor
from .terms import Bind, Contains, History, Kind, Long, Millis, Number, Ref, Step, Timestamp, fail, ok

SUITE = "legacy-fields"
COLL = "entries"
ONE = {"_id": 1, "x": 1}
TWO = {"_id": 2, "x": 2}
KEY = {"_id": 1}
FLAGS = {"find": ("mirrored", "readOnce", "oplogReplay", "allowSpeculativeMajorityRead"),
         "count": ("mirrored",), "distinct": ("mirrored",),
         "aggregate": ("isMapReduceCommand", "$_requestReshardingResumeToken")}
CONSTANTS = {"localNow": Millis(1700000000000), "clusterTime": Timestamp(0)}
EXTRAS = {"jsScope": {}, "isMapReduce": False, "userRoles": []}
WRONG = {"localNow": Timestamp(0), "clusterTime": Millis(0), "jsScope": [], "isMapReduce": "no",
         "userRoles": {}}


def command(op):
    args = {"find": {"filter": KEY}, "count": {"query": KEY}, "distinct": {"key": "x", "query": KEY},
            "aggregate": {"pipeline": [{"$match": KEY}], "cursor": {}},
            "update": {"updates": [{"q": KEY, "u": {"$inc": {"x": 1}}}]},
            "delete": {"deletes": [{"q": KEY, "limit": 1}]},
            "findAndModify": {"query": KEY, "update": {"$inc": {"x": 1}}}}
    return {op: COLL, **args[op]}


@dataclass
class Case:
    name: str
    profile: str = "standalone"
    steps: list = field(default_factory=list)

    @property
    def db(self):
        return "legacy_" + self.name

    def add(self, rule, request, reply, *, db=None):
        self.steps.append(Step(("wire.body", "wire.frame", rule), {**request, "$db": db or self.db}, reply))

    def seed(self):
        self.add("insert.batch", {"insert": COLL, "documents": [ONE, TWO]}, ok(n=2))

    def check(self, rows):
        self.add("legacy.read", {"find": COLL, "sort": KEY}, cursor(rows, self.db + "." + COLL))

    def finish(self):
        return History(self.db, tuple(self.steps), self.profile)


def read(op, field_name, value, label):
    case = Case(op + "_" + field_name.lstrip("$").lower() + "_" + label)
    case.seed()
    expected = {"count": ok(n=Number(1, True)), "distinct": ok(values=[1])}
    reply = expected.get(op, cursor([ONE], case.db + "." + COLL))
    cmd = {**command(op), field_name: value}
    case.add("legacy.flags", cmd, reply)
    return case.finish()


def constants(op):
    case = Case("constants_" + op)
    case.seed()
    base = command(op)
    for field_name, value in WRONG.items():
        bad = {**CONSTANTS, **EXTRAS, field_name: value}
        case.add("legacy.constant_type", {**base, "runtimeConstants": bad}, fail(14))
    for omit in CONSTANTS:
        missing = {k: v for k, v in CONSTANTS.items() if k != omit}
        case.add("legacy.constant_type", {**base, "runtimeConstants": missing}, fail(40414))
    case.check([ONE, TWO])
    return case.finish()


def denied_constants():
    case = Case("aggregate_boundary")
    case.seed()
    for optional in ({}, EXTRAS):
        cmd = {**command("aggregate"), "runtimeConstants": {**CONSTANTS, **optional}, "fromMongos": False}
        case.add("legacy.constant_scope", cmd, fail(463840))
    for name in ("$$IS_MR", "$$JS_SCOPE"):
        cmd = {"aggregate": COLL, "pipeline": [{"$addFields": {"testField": name}}], "cursor": {}}
        case.add("legacy.constant_scope", cmd, fail(51144))
    return case.finish()


def router():
    case = Case("router_constants", replica.ROUTER)
    case.seed()
    for op, code in (("update", 51195), ("findAndModify", 51196)):
        case.add("legacy.router", {**command(op), "runtimeConstants": CONSTANTS}, fail(code))
        case.check([ONE, TWO])
    return case.finish()


def modify(size, single):
    case = Case("modify_" + str(size) + "_" + str(int(single)))
    case.seed()
    cmd = {**command("findAndModify"), "batchSize": size, "singleBatch": single}
    metadata = Contains({"n": Number(1, True), "updatedExisting": True})
    case.add("legacy.modify", cmd, Contains({"ok": Number(1), "value": ONE, "lastErrorObject": metadata},
                                              ("cursor", "writeErrors", "writeConcernError")))
    case.check([{"_id": 1, "x": 2}, TWO])
    return case.finish()


def remove(bypass, timestamps):
    case = Case("delete_" + str(int(bypass)) + "_" + str(int(timestamps)))
    case.seed()
    cmd = {**command("delete"), "bypassDocumentValidation": bypass, "bypassEmptyTsReplacement": timestamps}
    case.add("legacy.remove", cmd, ok(n=1))
    case.check([TWO])
    return case.finish()


def transaction():
    case = Case("read_once_transaction", "replica")
    case.seed()
    case.add("session.start", {"startSession": 1}, ok(id=Contains({"id": Bind("session", Kind.UUID)})),
             db="admin")
    lsid = {"id": Ref("session", Kind.UUID)}
    cmd = {**command("find"), "readOnce": True, "readConcern": {"level": "snapshot"},
           "lsid": lsid, "txnNumber": Long(1), "stmtId": 0, "startTransaction": True, "autocommit": False}
    case.add("legacy.transaction", cmd, fail(263))
    case.add("session.end", {"endSessions": [lsid]}, ok(), db="admin")
    return case.finish()


def view():
    case = Case("read_once_view")
    case.seed()
    case.add("legacy.view", {"create": "identity", "viewOn": COLL, "pipeline": []}, ok())
    case.add("legacy.view", {"find": "identity", "readOnce": True}, fail(168))
    return case.finish()


def histories():
    for op, flags in FLAGS.items():
        for option in flags:
            for value in ((False,) if op == "aggregate" or option == "allowSpeculativeMajorityRead"
                          else (False, True)):
                yield read(op, option, value, "on" if value else "off")
    for op in ("find", "count", "aggregate"):
        yield read(op, "$queryOptions", {}, "empty")
    yield read("count", "fields", {"x": 1}, "shell")
    for op in ("find", "aggregate", "update", "delete", "findAndModify"):
        yield constants(op)
    yield denied_constants()
    yield router()
    for a in (False, True):
        for b in (False, True):
            yield modify(int(a), b)
            yield remove(a, b)
    yield transaction()
    yield view()
