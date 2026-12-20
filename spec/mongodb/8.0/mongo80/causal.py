"""Causal read and write obligations for a single voting data-bearing member."""

from dataclasses import replace

from .bulk import Bulk
from .histories import seed
from .sessions import Sessions
from .snapshot import majority
from .terms import Bind, Contains, Kind, Ref, TimeFloor, require


def cluster(stamp):
    return Contains({"clusterTime": stamp, "signature": Contains({"hash": Kind.BINARY, "keyId": Kind.INT64})})


class Clock:
    """One session. Never predict a literal server timestamp."""

    def __init__(self):
        self.operation = None
        self.cluster = None
        self.serial = 0

    def observe(self):
        self.serial += 1
        op = Bind("operation" + str(self.serial), TimeFloor(self.operation) if self.operation else Kind.LOGICAL_TIME)
        ct = Bind("cluster" + str(self.serial), TimeFloor(self.cluster) if self.cluster else Kind.LOGICAL_TIME)
        self.operation, self.cluster = Ref(op.name), Ref(ct.name)
        return {"operationTime": op, "$clusterTime": cluster(ct)}

    def concern(self, *, level=None, enabled=True):
        rc = {"level": level} if level else {}
        if self.operation and enabled:
            rc["afterClusterTime"] = self.operation
        return {"readConcern": rc} if rc else {}


class Causal(Sessions):
    def __init__(self, name, database="contract"):
        super().__init__("causal_" + name, database)
        self.clock = Clock()
        self.reader = self.start()

    def issue_causal(self, request):
        require(self.reader in self.active, "active causal session")
        cmd = next(iter(request))
        require(cmd in ("insert", "update", "delete", "findAndModify", "find", "distinct", "aggregate"),
                "causal command")
        require("readConcern" not in request, "read concern derived from causality")
        reading = cmd in ("find", "distinct", "aggregate")
        if reading:
            require(self.issue(request, self.reader) is None, "single batch causal read")
        else:
            majority(self.model, request)
        step = self.model.steps.pop()
        self._append(step, reading)

    def _append(self, step, reading):
        rules = list(step.rules)
        if not reading:
            rules.append("session.attach")
        rc = self.clock.concern(level="majority" if reading else None)
        if self.clock.operation:
            if reading:
                rules.append("causal.read")
            elif step.command == "bulkWrite":
                rules.append("causal.bulk")
            elif step.command in DDL:
                rules.append("causal.catalog")
            else:
                rules.append("causal.write")
        rules.append("causal.clocks")
        body = {**step.request, **rc, "lsid": {"id": self.reader}}
        expect = Contains({**step.expect.fields, **self.clock.observe()}, step.expect.absent)
        self.model.steps.append(replace(step, request=body, expect=expect, rules=tuple(rules)))

    def catalog(self, command):
        require(self.reader in self.active and self.clock.operation, "first establish a causal session")
        require(next(iter(command)) in DDL, "causal catalog write")
        self.model.issue(command)
        step = self.model.steps.pop()
        self._append(replace(step, request={**step.request, "writeConcern": {"w": "majority"}}), False)

    def bulk(self):
        require(self.reader in self.active and self.clock.operation, "first establish a causal session")
        require(not self.model.state.data, "fresh namespaces")
        names = (self.collection, self.collection + "_other")
        bulk = Bulk(self.model.database, names)
        bulk.issue([{"insert": 0, "document": {"_id": 1, "v": 1}},
                    {"insert": 1, "document": {"_id": 1, "v": 3}},
                    {"update": 0, "filter": {"_id": 1}, "updateMods": {"$inc": {"v": 8}}}])
        step, *checks = bulk.finish().steps
        self._append(replace(step, request={**step.request, "writeConcern": {"w": "majority"}},
                             rules=(*step.rules, "bulk.concern")), False)
        self.model.steps.extend(checks)
        self.model.state.data = bulk.states[0]


DDL = ("create", "createIndexes", "drop", "dropDatabase", "dropIndexes")


def catalog_cases():
    for cmd in DDL:
        m = Causal(cmd, "catalog_causal_" + cmd)
        c = m.collection
        index = {"name": "by_v", "key": {"v": 1}}
        create_index = {"createIndexes": c, "indexes": [index]}
        if cmd != "create":
            m.model.issue({"create": c})
        if cmd == "dropIndexes":
            m.model.issue(create_index)
        m.issue_causal({"find": c, "sort": {"_id": 1}})
        m.catalog({
            "create": {"create": c}, "createIndexes": create_index,
            "drop": {"drop": c}, "dropDatabase": {"dropDatabase": 1},
            "dropIndexes": {"dropIndexes": c, "index": "by_v"},
        }[cmd])
        if cmd == "dropDatabase":
            m.model.issue({"listDatabases": 1, "filter": {"name": m.model.database}, "nameOnly": True})
        elif cmd in ("create", "drop"):
            m.model.issue({"listCollections": 1, "filter": {"name": c}, "nameOnly": True})
        else:
            m.model.issue({"listIndexes": c})
        m.manage("endSessions", m.reader)
        yield m.finish()


def histories():
    yield from catalog_cases()
    m = Causal("bulk")
    m.issue_causal({"find": m.collection, "sort": {"_id": 1}})
    m.bulk()
    m.issue_causal({"find": m.collection, "sort": {"_id": 1}})
    m.manage("endSessions", m.reader)
    yield m.finish()

    for cmd in ("insert", "update", "delete", "findAndModify"):
        m = Causal(cmd)
        c = m.collection
        majority(m.model, {"insert": c, "documents": seed()})
        m.issue_causal({"find": c, "sort": {"_id": 1}})
        change = {"$inc": {"v": 12}}
        key = {"_id": 4}
        m.issue_causal({
            "insert": {"insert": c, "documents": [{"_id": 6, "v": 60}]},
            "update": {"update": c, "updates": [{"q": key, "u": change}]},
            "delete": {"delete": c, "deletes": [{"q": key, "limit": 1}]},
            "findAndModify": {"findAndModify": c, "query": key, "update": change, "new": True},
        }[cmd])
        m.issue_causal({"find": c, "sort": {"_id": 1}})
        m.manage("endSessions", m.reader)
        yield m.finish()

    for duplicate in (False, True):
        m = Causal("error" if duplicate else "sequence")
        c = m.collection
        if duplicate:
            majority(m.model, {"insert": c, "documents": seed()})
            m.issue_causal({"insert": c, "documents": [{"_id": 1, "v": 0}]})
        else:
            m.issue_causal({"insert": c, "documents": seed()})
        m.issue_causal({"find": c, "sort": {"_id": 1}})
        m.issue_causal({"update": c, "updates": [{"q": {"_id": 2}, "u": {"$inc": {"v": 3}}}]})
        m.issue_causal({"aggregate": c, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {}})
        m.issue_causal({"insert": c, "documents": [{"_id": 6, "v": 60}]})
        m.issue_causal({"delete": c, "deletes": [{"q": {"_id": 1}, "limit": 1}]})
        m.issue_causal({"distinct": c, "key": "v"})
        m.issue_causal({"find": c, "sort": {"_id": 1}})
        m.manage("endSessions", m.reader)
        yield m.finish()
