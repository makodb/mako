"""Expanded change streams on both sides of one cross-database rename."""

from copy import deepcopy
from dataclasses import replace

from .model import Model, State
from .snapshot import majority
from .streams import CURSOR, WIRE, empty_batch
from .terms import (Bind, CollectionOf, Contains, History, IfPresent, Kind, Long, NamespaceIn,
                    Ref, Step, TimeFloor, fail, ok, require)


DOCS = ({"_id": 1, "a": "one"}, {"_id": 2, "b": "two"}, {"_id": 3, "b": "three"})
INDEXES = ({"key": {"a": 1}, "name": "a_1"}, {"key": {"b": 1}, "name": "b_1"})


class Watch:
    def __init__(self, steps, target, database):
        self.steps = steps
        self.db = target.database
        self.coll = target.collection
        self.scope = database
        self.clock = None
        self.cursor = Ref(self.db + "Cursor")
        self.ns = self.db + "." + self.coll
        self.more = self.coll
        if database:
            self.ns = Ref(self.db + "Namespace")
            self.more = CollectionOf(self.ns, self.db)
        request = {"aggregate": 1 if database else self.coll, "pipeline": [{"$changeStream": {
            "showExpandedEvents": True}}], "cursor": {"batchSize": 0}, "$db": self.db}
        cursor = Contains({"id": Bind(self.cursor.name, Kind.LIVE_CURSOR, fresh=True),
                           "ns": Bind(self.ns.name, NamespaceIn(self.db)) if database else self.ns,
                           "firstBatch": [], "postBatchResumeToken": Kind.TOKEN})
        steps.append(Step((*CURSOR, "aggregate.read", "aggregate.source", "cross.open"), request, ok(cursor=cursor)))

    def request(self, count):
        require(self.cursor is not None, "cannot reuse an invalidated stream")
        return {"getMore": self.cursor, "collection": self.more, "batchSize": count, "maxTimeMS": 100,
                "$db": self.db}

    def receive(self, operation, rule, coll=None, uid=None, *, document=None, **fields):
        terminal = operation == "invalidate"
        require(terminal == (coll is None and uid is None) and (not terminal or not self.scope),
                "only collection invalidations omit the namespace")
        req = self.request(2 if terminal else 1)
        suffix = str(len(self.steps))
        lower = TimeFloor(self.clock) if self.clock else Kind.LOGICAL_TIME
        self.clock = Ref("crossTime" + suffix)
        row = {"operationType": operation, "_id": Bind("crossToken" + suffix, Kind.TOKEN, fresh=True),
               "clusterTime": Bind(self.clock.name, lower), "wallTime": Kind.WALL_TIME, **fields}
        absent = ["updateDescription", "fullDocumentBeforeChange"]
        if terminal:
            absent.extend(("ns", "to"))
        else:
            row["ns"] = Contains({"db": self.db, "coll": coll})
            # The release's driver event inventory leaves the rename UUID conditional.
            row["collectionUUID"] = IfPresent(uid) if operation == "rename" else uid
        if document is None:
            absent.extend(("documentKey", "fullDocument"))
        else:
            row.update(documentKey={"_id": document["_id"]}, fullDocument=document)
        cursor = Contains({"id": Long(0) if terminal else self.cursor, "ns": self.ns,
                           "nextBatch": [Contains(row, tuple(absent))], "postBatchResumeToken": Kind.TOKEN})
        self.steps.append(Step((*CURSOR, "stream.await", rule), req, ok(cursor=cursor), pending=empty_batch(req)))
        if terminal:
            self.cursor = None

    def end(self, invalidate):
        if invalidate:
            self.receive("invalidate", "stream.invalidate")
            return
        req = self.request(1)
        self.steps.append(Step((*CURSOR, "stream.empty"), req, empty_batch(req)))
        kill = {"killCursors": self.more, "cursors": [self.cursor], "$db": self.db}
        result = ok(cursorsKilled=[self.cursor], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[])
        self.steps.append(Step((*WIRE, "cursor.kill"), kill, result))
        self.cursor = None

    def marker(self, model):
        doc = {"_id": 99, "after": model.collection}
        majority(model, {"insert": model.collection, "documents": [doc]})
        self.steps.extend(model.steps)
        model.steps.clear()
        self.receive("insert", "cross.marker", model.collection, model.state.catalog.identity, document=doc)


def describe(model):
    model.issue({"listCollections": 1, "filter": {"name": model.collection}, "nameOnly": False})
    return model.state.catalog.identity


def seed(steps, model, records, indexes):
    model.issue({"create": model.collection})
    majority(model, {"insert": model.collection, "documents": list(records)})
    for spec in indexes:
        model.issue({"createIndexes": model.collection, "indexes": [spec]})
    uid = describe(model)
    steps.extend(model.steps)
    model.steps.clear()
    return uid


def inspect(steps, model):
    if model.state.catalog.exists:
        describe(model)
        model.issue({"listIndexes": model.collection})
    else:
        model.issue({"listCollections": 1, "filter": {"name": model.collection}, "nameOnly": True})
    model.issue({"find": model.collection, "sort": {"_id": 1}})
    steps.extend(replace(s, rules=(*s.rules, "cross.catalog")) for s in model.steps)
    model.steps.clear()


def destination(watch, new_id, previous):
    temp = Ref("temporaryName")
    bind = Bind(temp.name, Kind.RENAME_TEMP)
    if watch.scope:
        watch.receive("create", "cross.build", bind, new_id)
        for index in INDEXES:
            watch.receive("createIndexes", "cross.build", temp, new_id,
                          operationDescription=Contains({"indexes": [Contains(index)]}))
        for doc in DOCS:
            watch.receive("insert", "cross.insert", temp, new_id, document=doc)
    final = {"db": watch.db, "coll": watch.coll}
    desc = Contains({"to": final, "dropTarget": previous}) if previous else Contains({"to": final}, ("dropTarget",))
    watch.receive("rename", "cross.renamed", temp if watch.scope else bind, new_id,
                  operationDescription=desc, to=final)


def history(mode, database):
    require(mode in ("fresh", "replace", "reject") and type(database) is bool, "two scopes, three destinations")
    label = mode + ("_databases" if database else "_collections")
    steps = []
    src = Model("source", "items", "catalog_src_" + label)
    dst = Model("target", "moved", "catalog_dst_" + label)
    seed(steps, Model("guard", "control", dst.database), [{"_id": 0}], [])
    source = seed(steps, src, DOCS, INDEXES)
    previous = None
    if mode != "fresh":
        previous = seed(steps, dst, [{"_id": 4, "old": 1}], [{"key": {"old": 1}, "name": "old_1"}])
    left, right = Watch(steps, src, database), Watch(steps, dst, database)
    command = {"renameCollection": src.database + "." + src.collection,
               "to": dst.database + "." + dst.collection}
    if previous:
        command["dropTarget"] = mode == "replace"
    accepted = mode != "reject"
    steps.append(Step((*WIRE, "cross.copy"), {**command, "$db": "admin"}, ok() if accepted else fail()))
    if accepted:
        generation = dst.state.catalog.generation + 1
        dst.state = deepcopy(src.state)
        dst.state.catalog.generation = generation
        dst.state.catalog.identity = None
        src.state = State()
    inspect(steps, src)
    inspect(steps, dst)
    if accepted:
        left.receive("drop", "cross.dropped", src.collection, source)
        destination(right, dst.state.catalog.identity, previous)
    else:
        left.marker(src)
    if database or not accepted:
        right.marker(dst)
    left.end(accepted and not database)
    right.end(accepted and not database)
    return History("cross_rename_" + label, tuple(steps), "replica")


def histories():
    return tuple(history(mode, database) for mode in ("fresh", "replace", "reject") for database in (True, False))
