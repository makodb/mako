"""Catalog events and the terminal position of a stream."""

from .streams import CURSOR, WIRE, Stream, empty_batch
from .terms import Bind, Contains, Kind, Long, Ref, Step, TimeFloor, fail, ok, require


class CatalogWatch(Stream):
    def _notice(self, name, rule, *, absent=(), identity=None, **details):
        terminal = name == "invalidate"
        req = self._request()
        if terminal:
            # Leave room to reach end of stream after returning the terminal event.
            req["batchSize"] = 2
        if identity is None:
            suffix = str(len(self.model.steps))
            token, time = Ref("catalogToken" + suffix), Ref("catalogTime" + suffix)
            lower = TimeFloor(self.clock) if self.clock else Kind.LOGICAL_TIME
            expected_id, expected_time = Bind(token.name, Kind.TOKEN, fresh=True), Bind(time.name, lower)
        else:
            token, time = identity
            require(type(token) is type(time) is Ref, "reuse the delivered catalog event")
            expected_id, expected_time = token, time
        row = Contains({"operationType": name, "_id": expected_id,
                        "clusterTime": expected_time, "wallTime": Kind.WALL_TIME, **details},
                       ("documentKey", "updateDescription", "fullDocument", "lsid", "txnNumber", *absent))
        cursor = Contains({"id": Long(0) if terminal else self.handle, "ns": self.ns, "nextBatch": [row],
                           "postBatchResumeToken": Kind.TOKEN})
        self.model.steps.append(Step((*CURSOR, "stream.await", rule), req, ok(cursor=cursor),
                                     pending=empty_batch(req)))
        self.clock = time
        if terminal:
            self.handle = None
            self.positions[token] = self.index
            self.invalidated.add(token)
        return token


class CatalogStream(CatalogWatch):
    def __init__(self, operation):
        require(operation in ("drop", "rename", "dropDatabase"), "invalidating operation")
        super().__init__(operation, scope="database" if operation == "dropDatabase" else "collection",
                         database="catalog_watch_" + operation)
        self.operation = operation

    def invalidate(self):
        require(self.handle is not None and self.index == len(self.log), "drain earlier events first")
        if self.operation == "rename":
            dest = "renamed"
            db = self.model.database
            self.model.issue({"renameCollection": self.ns, "to": db + "." + dest})
            self._notice("rename", "stream.rename", ns=Contains(self.namespace),
                         to=Contains({"db": db, "coll": dest}))
        elif self.operation == "drop":
            self.model.issue({"drop": self.collection})
            self._notice("drop", "stream.drop", ns=Contains(self.namespace))
        else:
            self.model.issue({"dropDatabase": 1})
            self._notice("drop", "stream.drop", ns=Contains(self.namespace))
            self._notice("dropDatabase", "stream.database_drop", ns={"db": self.model.database})
        return self._notice("invalidate", "stream.invalidate")

    def restart(self, token):
        require(self.operation == "drop" and token in self.invalidated, "dropped collection token")
        invalid = {**self._watch({"resumeAfter": token}), "cursor": {"batchSize": 1}}
        self.model.steps.append(Step((*WIRE, "stream.resume_invalid"), invalid, fail()))
        self.open(startAfter=token)
        self.write("insert", 4, {"new": True})
        self.next()
        self.empty()
        self.close()


def histories():
    for name in ("drop", "rename", "dropDatabase"):
        m = CatalogStream(name)
        m.open()
        token = m.invalidate()
        if name == "drop":
            m.restart(token)
        yield m.finish()
