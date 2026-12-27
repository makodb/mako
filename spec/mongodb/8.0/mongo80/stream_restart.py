"""Collection watches across distinct incarnations of the same namespace."""

from dataclasses import replace

from .model import Model
from .snapshot import majority
from .stream_catalog import CatalogWatch
from .streams import WIRE, empty_batch
from .terms import Bind, Contains, Kind, Long, Ref, Step, fail, ok, require


class Restart(CatalogWatch):
    def __init__(self, label, filtered, *, database=None, seed=True):
        require(type(filtered) is bool, "explicit insert filter choice")
        super().__init__("restart_" + label, database=database or "catalog_resume_" + label, seed=seed)
        self.filtered = filtered

    def _watch(self, options):
        request = super()._watch(options)
        if self.filtered:
            request["pipeline"].append({"$match": {"operationType": "insert"}})
        return request

    def mark(self, rule):
        step = self.model.steps[-1]
        self.model.steps[-1] = replace(step, rules=(*step.rules, rule))

    def open(self, **options):
        super().open(**options)
        if self.filtered:
            self.mark("stream.filtered")
        if "startAfter" in options:
            self.mark("stream.restart_name")

    def remove(self, operation):
        """Change the catalog without manufacturing insert events for a prior identity."""
        old = self.model
        if operation == "rename":
            old.issue({"renameCollection": self.ns, "to": old.database + ".moved"})
            # This majority write on the old identity must never reach the new stream.
            majority(old, {"insert": "moved", "documents": [{"_id": 2, "wrong": True}]})
            old.issue({"find": "moved", "sort": {"_id": 1}})
        elif operation == "dropDatabase":
            old.issue({"dropDatabase": 1})
        else:
            require(operation == "drop", "invalidating command")
            old.issue({"drop": self.collection})
        # Keep the same watched namespace and log. Its data and catalog start empty.
        self.model = Model(old.name, self.collection, old.database)
        self.model.steps.extend(old.steps)

    def terminal(self, operation, *, replay=False):
        require(self.handle is not None and self.index == len(self.log), "drain the live collection first")
        stale = self._request()
        if self.filtered:
            req = self._request()
            token = Ref("endToken" + str(self.serial))
            cursor = Contains({"id": Long(0), "ns": self.ns, "nextBatch": [],
                               "postBatchResumeToken": Bind(token.name, Kind.TOKEN, fresh=True)})
            self.model.steps.append(Step((*WIRE, "cursor.reply", "stream.await", "stream.filtered_end"),
                                         req, ok(cursor=cursor), pending=empty_batch(req)))
            self.handle = None
            self.positions[token] = self.index
            self.invalidated.add(token)
        else:
            if operation == "rename":
                self._notice("rename", "stream.rename", ns=Contains(self.namespace),
                             to=Contains({"db": self.database, "coll": "moved"}))
            else:
                self._notice("drop", "stream.drop", ns=Contains(self.namespace))
            if replay:
                self.mark("stream.again")
            token = self._notice("invalidate", "stream.invalidate")
            if replay:
                self.mark("stream.again")
        self._finish_cursor(stale)
        return token

    def _finish_cursor(self, stale):
        self.model.steps.append(Step((*WIRE, "stream.dead"), stale, fail(43)))

    def restart(self, token):
        require(self.handle is None and token in self.invalidated, "need a terminal token")
        invalid = {**self._watch({"resumeAfter": token}), "cursor": {"batchSize": 1}}
        self.model.steps.append(Step((*WIRE, "stream.resume_invalid"), invalid, fail()))
        self.open(startAfter=token)


def history(operation, filtered, before, twice=False):
    require(type(before) is type(twice) is bool and (not twice or operation == "drop" and not filtered),
            "second drop replays both catalog events")
    name = f"{operation}_{int(filtered)}_{int(before)}_{int(twice)}"
    m = Restart(name, filtered)
    m.open()
    m.write("insert", 1, {"generation": 1})
    m.next()
    m.remove(operation)
    token = m.terminal(operation)
    if twice:
        m.model.issue({"create": m.collection})
        m.remove("drop")
        m.restart(token)
        token = m.terminal("drop", replay=True)
    if before:
        m.write("insert", 1, {"generation": 3 if twice else 2})
    m.restart(token)
    if not before:
        m.empty()
        m.write("insert", 1, {"generation": 3 if twice else 2})
    m.next()
    m.mark("stream.recreated")
    m.empty()
    m.close()
    return m.finish()


def histories():
    for before in (False, True):
        for operation in ("drop", "dropDatabase", "rename"):
            for filtered in (False, True):
                yield history(operation, filtered, before)
        yield history("drop", False, before, twice=True)
