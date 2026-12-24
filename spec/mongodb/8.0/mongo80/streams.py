"""A committed change log with one live watch at a time."""

from copy import deepcopy
from dataclasses import dataclass, replace

from .model import Model
from .snapshot import majority
from .terms import Bind, CollectionOf, Contains, Kind, Long, NamespaceIn, OneOf, Ref, Step, TimeFloor, fail, ok, require

WIRE = ("wire.frame", "wire.body")
CURSOR = (*WIRE, "cursor.reply", "stream.batch")


@dataclass(frozen=True)
class Change:
    operation: str
    key: int
    before: dict | None
    after: dict | None
    namespace: dict | None = None
    transaction: tuple[Ref, Long] | None = None
    captured: bool = False
    shard_key: tuple[str, ...] = ()


@dataclass(frozen=True)
class Images:
    before: str | None = None
    after: str | None = None

    def stage(self, lookup):
        require(self.before in (None, "off", "whenAvailable", "required")
                and self.after in (None, "default", "whenAvailable", "required")
                and not (self.after and lookup), "image selection")
        options = {}
        if self.before:
            options["fullDocumentBeforeChange"] = self.before
        if self.after or lookup:
            options["fullDocument"] = self.after or "updateLookup"
        return options


def event(change, namespace, token, time, lookup=False, current=None, images=Images()):
    """Check exact user data and delta fields, leaving other event metadata open."""
    document = change.before if change.operation == "delete" else change.after
    key = {field: document[field] for field in change.shard_key}
    key["_id"] = change.key
    body = {"_id": token, "ns": Contains(namespace), "documentKey": key,
            "clusterTime": time, "wallTime": Kind.WALL_TIME}
    absent = ("collectionUUID",)
    if change.operation != "insert" and images.before in ("whenAvailable", "required"):
        require(change.captured or images.before == "whenAvailable", "missing required pre-image")
        body["fullDocumentBeforeChange"] = change.before if change.captured else None
    else:
        absent = (*absent, "fullDocumentBeforeChange")
    if change.transaction:
        owner, number = change.transaction
        body.update(lsid=Contains({"id": owner}), txnNumber=number)
    else:
        absent = (*absent, "lsid", "txnNumber")
    op = change.operation
    if op == "delete":
        return Contains({**body, "operationType": op}, (*absent, "updateDescription", "fullDocument"))
    require(op in ("insert", "replace", "update"), "modeled stream event")
    full = Contains({**body, "operationType": "insert" if op == "insert" else "replace",
                     "fullDocument": change.after}, (*absent, "updateDescription"))
    if op != "update":
        return full
    before, after = change.before, change.after
    updated = {k: value for k, value in after.items() if k not in before or before[k] != value}
    removed = [k for k in before if k not in after]
    require(len(removed) <= 1 and (removed or updated), "single removal or field change")
    delta = Contains({"updatedFields": updated, "removedFields": removed, "truncatedArrays": []})
    fields = {**body, "operationType": op, "updateDescription": delta}
    if lookup:
        fields["fullDocument"] = deepcopy(current)
    elif images.after in ("whenAvailable", "required"):
        require(change.captured or images.after == "whenAvailable", "missing required post-image")
        fields["fullDocument"] = change.after if change.captured else None
    else:
        absent = (*absent, "fullDocument")
    return OneOf((Contains(fields, absent), full))


def empty_batch(request):
    coll = request["collection"]
    ns = coll.namespace if type(coll) is CollectionOf else request["$db"] + "." + coll
    return ok(cursor=Contains({"id": request["getMore"], "ns": ns, "nextBatch": [],
                               "postBatchResumeToken": Kind.TOKEN}))


class Stream:
    """A resume position denotes the next event, independent of the cursor id."""

    def __init__(self, name, lookup=False, *, scope="collection", database="contract",
                 images=Images(), capture=False, expanded=None, seed=True):
        require(scope in ("collection", "database", "cluster"), "stream scope")
        self.model = Model("stream_" + name, "stream_" + name, database)
        self.scope = scope
        self.database = "admin" if scope == "cluster" else database
        self.collection = self.model.collection
        self.continuation = self.collection
        self.namespace = {"db": self.model.database, "coll": self.collection}
        self.ns = self.model.database + "." + self.collection
        self.log = []
        self.lookup = lookup
        self.images = images
        require(expanded is None or type(expanded) is bool and scope == "database",
                "explicit event expansion on database watches")
        self.expanded = expanded
        self.handle = None
        self.positions = {}
        self.invalidated = set()
        self.times = {}
        self.index = 0
        self.tokens = {}
        self.serial = 0
        self.clock = None
        require(type(seed) is bool and (seed or not capture and scope in ("collection", "database")),
                "a watch without a seed must have a user database and explicit setup")
        if capture:
            self.model.issue({"create": self.collection, "changeStreamPreAndPostImages": {"enabled": True}})
        if seed:
            majority(self.model, {"insert": self.collection, "documents": [{"_id": 0}]})

    def write(self, operation, key, value=None):
        require(type(key) is int and key > 0, "explicit positive _id")
        c = self.collection
        before = deepcopy(self.model.state.data.get(key))
        if operation == "insert":
            require(type(value) is dict and "_id" not in value, "document body")
            cmd = {"insert": c, "documents": [{"_id": key, **value}]}
        elif operation == "delete":
            require(value is None, "no delete value")
            cmd = {"delete": c, "deletes": [{"q": {"_id": key}, "limit": 1}]}
        else:
            require(operation in ("update", "replace") and type(value) is dict and value,
                    "update specification")
            require((operation == "update") == next(iter(value)).startswith("$"), "update kind")
            if operation == "update":
                require(set(value) <= {"$inc", "$set", "$unset"}
                        and all("." not in k for fields in value.values() for k in fields),
                        "top-level changes only")
            cmd = {"update": c, "updates": [{"q": {"_id": key}, "u": value}]}
        majority(self.model, cmd)
        after = deepcopy(self.model.state.data.get(key))
        if before != after:
            self.log.append(Change(operation, key, before, after, captured=self.model.state.catalog.images))

    def _watch(self, options):
        stage = self.images.stage(self.lookup)
        if self.expanded is not None:
            stage["showExpandedEvents"] = self.expanded
        if self.scope == "cluster":
            stage["allChangesForCluster"] = True
        source = self.collection if self.scope == "collection" else 1
        return {"aggregate": source, "pipeline": [{"$changeStream": {**stage, **options}}],
                "cursor": {"batchSize": 0}, "$db": self.database}

    def other_insert(self, model, doc):
        require(self.handle is not None and model.database not in ("admin", "local", "config")
                and not model.collection.startswith("system.") and not model.steps
                and (model.database, model.collection) != (self.model.database, self.collection),
                "separate fresh user collection")
        majority(model, {"insert": model.collection, "documents": [doc]})
        self.model.steps.extend(model.steps)
        if self.scope == "cluster" or self.scope == "database" and self.database == model.database:
            ns = {"db": model.database, "coll": model.collection}
            self.log.append(Change("insert", doc["_id"], None, deepcopy(doc), ns))

    def open(self, **options):
        require(self.handle is None and len(options) <= 1, "one starting point on a new stream")
        rules = [*CURSOR, "aggregate.read", "aggregate.source"]
        if self.images != Images():
            rules.append("stream.images")
        if self.expanded is not None:
            rules.append("stream.expansion")
        rules.append("stream.watch" if self.scope == "collection" else "stream." + self.scope)
        self.index = len(self.log)
        if options:
            key, ref = next(iter(options.items()))
            require(key in ("resumeAfter", "startAfter", "startAtOperationTime"), "unknown resume mode")
            positions = self.times if key == "startAtOperationTime" else self.positions
            require(type(ref) is Ref and ref in positions, "unknown stream position")
            require(ref not in self.invalidated or key == "startAfter", "invalidate requires startAfter")
            self.index = positions[ref]
            rules.append("stream.at_time" if key == "startAtOperationTime" else "stream.resume")
        self.clock = None
        self.serial += 1
        self.handle = Ref("streamCursor" + str(self.serial))
        namespace = self.ns
        if self.scope != "collection":
            self.ns = Ref("streamNS" + str(self.serial))
            self.continuation = CollectionOf(self.ns, self.database)
            namespace = Bind(self.ns.name, NamespaceIn(self.database))
        cursor = Contains({"id": Bind(self.handle.name, Kind.LIVE_CURSOR), "ns": namespace,
                           "firstBatch": [], "postBatchResumeToken": Kind.TOKEN})
        self.model.steps.append(Step(tuple(rules), self._watch(options), ok(cursor=cursor)))

    def _request(self):
        require(self.handle is not None, "open a stream before reading it")
        return {"getMore": self.handle, "collection": self.continuation, "batchSize": 1,
                "maxTimeMS": 100, "$db": self.database}

    def empty(self):
        require(self.index == len(self.log), "there are still events to consume")
        req = self._request()
        token = Ref("batch" + str(len(self.model.steps)))
        self.positions[token] = self.index
        cursor = Contains({"id": self.handle, "ns": self.ns, "nextBatch": [],
                           "postBatchResumeToken": Bind(token.name, Kind.TOKEN)})
        self.model.steps.append(Step((*CURSOR, "stream.empty"), req, ok(cursor=cursor)))
        return token

    def next(self):
        require(not self.expanded, "expanded watch uses catalog notices")
        req = self._request()
        require(self.index < len(self.log), "no pending change")
        entry = self.log[self.index]
        rules = [*CURSOR, "stream.await", "stream.data", "stream." + entry.operation]
        if entry.transaction:
            rules.append("stream.transaction")
        if self.images.before in ("whenAvailable", "required") and entry.operation != "insert":
            rules.append("stream.before")
        if self.images.after in ("whenAvailable", "required") and entry.operation == "update":
            rules.append("stream.after")
        if self.lookup and entry.operation == "update":
            rules.append("stream.lookup")
        if self.index in self.tokens:
            token, time = self.tokens[self.index]
            expected_id, expected_time = token, time
        else:
            token = Ref("event" + str(self.index))
            time = Ref("time" + str(self.index))
            self.tokens[self.index] = token, time
            self.positions[token] = self.index + 1
            self.times[time] = self.index
            expected_id = Bind(token.name, Kind.TOKEN, fresh=True)
            expected_time = Bind(time.name, TimeFloor(self.clock) if self.clock else Kind.LOGICAL_TIME)
        self.clock = time
        row = event(entry, entry.namespace or self.namespace, expected_id, expected_time,
                    self.lookup, self.model.state.data.get(entry.key), self.images)
        cursor = Contains({"id": self.handle, "ns": self.ns, "nextBatch": [row],
                           "postBatchResumeToken": Kind.TOKEN})
        self.model.steps.append(Step(tuple(rules), req, ok(cursor=cursor), pending=empty_batch(req)))
        self.index += 1
        return token, time

    def close(self):
        require(self.handle is not None, "no live stream")
        req = {"killCursors": self.continuation, "cursors": [self.handle], "$db": self.database}
        reply = ok(cursorsKilled=[self.handle], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[])
        self.model.steps.append(Step((*WIRE, "cursor.kill"), req, reply))
        self.handle = None

    def invalid(self, token, time):
        require(token in self.positions and time in self.times, "known resume inputs")
        for options in ({"resumeAfter": token, "startAfter": token},
                        {"resumeAfter": token, "startAtOperationTime": time},
                        {"startAfter": token, "startAtOperationTime": time}):
            self.model.steps.append(Step((*WIRE, "stream.exclusive"), self._watch(options), fail()))

    def finish(self):
        require(self.handle is None, "close stream before finishing")
        self.model.issue({"find": self.model.collection, "sort": {"_id": 1}})
        return replace(self.model.finish(), profile="replica")


def histories():
    for scope in ("collection", "database", "cluster"):
        m = Stream("scope_" + scope, scope=scope)
        m.open()
        m.other_insert(Model("other", "other_" + scope), {"_id": 1, "v": 10})
        m.other_insert(Model("far", "other_" + scope, "other_db"), {"_id": 2, "v": 20})
        m.write("insert", 3, {"v": 30})
        while m.index < len(m.log):
            m.next()
        m.empty()
        m.close()
        yield m.finish()

    for lookup in (False, True):
        m = Stream("data_" + str(lookup), lookup)
        m.open()
        m.empty()
        m.write("insert", 1, {"v": 1, "tag": "old", "unchanged": "x" * 96})
        m.next()
        m.write("update", 1, {"$inc": {"v": 3}, "$unset": {"tag": ""}})
        m.next()
        m.write("replace", 1, {"new": 9})
        m.next()
        m.write("delete", 1)
        m.next()
        m.write("delete", 1)
        m.write("insert", 2, {"v": 7})
        m.write("insert", 2, {"v": 8})
        m.next()
        m.empty()
        m.close()
        yield m.finish()

    m = Stream("lookup_deleted", True)
    m.open()
    m.write("insert", 1, {"v": 7, "untouched": "x" * 80})
    m.next()
    m.write("update", 1, {"$set": {"v": 9}})
    m.write("delete", 1)
    m.next()
    m.next()
    m.empty()
    m.close()
    yield m.finish()

    for key in ("resumeAfter", "startAfter", "startAtOperationTime"):
        m = Stream(key)
        m.open()
        m.write("insert", 1, {"v": 8})
        token, time = m.next()
        m.close()
        m.write("insert", 2, {"v": 10})
        m.open(**{key: time if key == "startAtOperationTime" else token})
        if key == "startAtOperationTime":
            m.next()
        m.next()
        m.empty()
        m.close()
        if key == "resumeAfter":
            m.invalid(token, time)
        yield m.finish()

    m = Stream("batch_resume")
    m.open()
    m.write("insert", 1, {"v": 1})
    m.next()
    checkpoint = m.empty()
    m.close()
    m.write("delete", 1)
    m.open(resumeAfter=checkpoint)
    m.next()
    m.empty()
    m.close()
    yield m.finish()
