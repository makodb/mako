"""Single-participant catalog transactions with one external observer."""

from copy import deepcopy
from dataclasses import replace

from .model import Model
from .sessions import Sessions
from .terms import Contains, IfPresent, Kind, Long, Number, OneOf, SourceReview, Step, fail, ok, require
from .transactions import Pending, read


LOCAL = "local"
LEVELS = (LOCAL, "majority", "snapshot")
INDEX = {"name": "x_1", "key": {"x": 1}}
OTHER = {"name": "y_1", "key": {"y": 1}}


def declaration(state, existed, level, request):
    """Return a rule and permission for a plain DDL statement."""
    command = next(iter(request))
    require(level in LEVELS and command in ("create", "createIndexes"), "explicit creation")
    if command == "create":
        require(set(request) == {"create"}, "plain collection declaration")
        if level != LOCAL:
            return "txn.catalog_level", False
        if state.catalog.exists:
            return "txn.catalog_exists", False
        return "txn.catalog_create", True
    require(set(request) == {"createIndexes", "indexes"} and request["indexes"]
            and all(i in (INDEX, OTHER) for i in request["indexes"]), "named ascending index set")
    found = all(state.catalog.indexes.get(i["name"]) == i for i in request["indexes"])
    if found:
        require(level == LOCAL, "only local existence checks in this domain")
        return "txn.catalog_noop", True
    if level != LOCAL:
        return "txn.catalog_level", False
    if existed or state.data:
        return "txn.catalog_target", False
    return "txn.catalog_build", True


class CatalogTransaction:
    def __init__(self, name, level=LOCAL, *, existing=False, indexed=False, populated=False):
        require(level in LEVELS and (existing or not (indexed or populated)), "catalog setup")
        self.sessions = Sessions("ddl_" + name, "catalog_txn_" + name)
        self.public = self.sessions.model
        self.name = "txn-catalog-" + name
        self.coll = self.public.collection
        self.steps = self.public.steps
        if existing:
            self.public.issue({"create": self.coll})
        if indexed:
            self.public.issue(self.index())
        if populated:
            self.public.issue(self.insert(1))
        self.session = self.sessions.start()
        self.tx = Pending(Long(1), level)
        self.private = Model(self.name, self.coll, self.public.database, profile="replica")
        self.private.state = deepcopy(self.public.state)
        self.rejected = False
        self.server_aborted = False
        self.ended = False

    def index(self, *indexes):
        return {"createIndexes": self.coll, "indexes": list(indexes or (INDEX,))}

    def insert(self, key):
        return {"insert": self.coll, "documents": [{"_id": key, "x": key}]}

    def listing(self):
        return {"listCollections": 1, "filter": {"name": self.coll}, "nameOnly": True}

    def observe(self):
        """All catalog commands here are outside the session."""
        for cmd in [self.listing(), *([{"listIndexes": self.coll}] if self.public.state.catalog.exists else []),
                    read(self.coll)]:
            self.public.issue(cmd)
            step = self.steps[-1]
            self.steps[-1] = replace(step, rules=(*step.rules, "txn.catalog_external"))

    def issue(self, request):
        require(not self.ended and not self.rejected, "cannot continue rejected or ended transaction")
        cmd = next(iter(request))
        require(request[cmd] == self.coll or request == self.listing(), "one private namespace")
        require(not {"writeConcern", "readConcern", "lsid", "txnNumber", "autocommit",
                     "startTransaction", "$db"}.intersection(request), "transaction-owned options")
        params = self.tx.fields(self.session)
        if not self.private.steps:
            params.update(startTransaction=True, readConcern={"level": self.tx.level})
            rules = ["txn.start", "txn.read_level"]
        else:
            rules = ["txn.continue"]
        before = self.private.state
        existed = before.catalog.exists
        allowed = True
        if cmd in ("create", "createIndexes"):
            rule, allowed = declaration(before, self.public.state.catalog.exists, self.tx.level, request)
            rules.append(rule)
        elif cmd in ("listCollections", "listIndexes"):
            allowed = False
            rules.append("txn.catalog_listing")
        else:
            require(cmd in ("insert", "update", "findAndModify", "find"), "catalog transaction CRUD")
            if cmd == "find":
                require(existed, "private read after creation")
                rules.append("txn.private")
            elif not existed:
                rules.append("txn.catalog_implicit")
        if not allowed:
            self.rejected = True
            self.server_aborted = "txn.catalog_exists" in rules
            error = fail(48) if self.server_aborted else fail()
            documented = SourceReview("txn.catalog_recreate", ok()) if self.server_aborted else None
            self.steps.append(Step(("wire.frame", "wire.body", *rules),
                                   {**request, **params, "$db": self.public.database}, error, review=documented))
            return
        if cmd == "createIndexes" and not existed:
            # Supply the new collection and its primary index to the
            # ordinary builder without generating a separate create.
            self.private.state.catalog.exists = True
        self.private.issue(request)
        step = self.private.steps[-1]
        require(step.expect.fields["ok"] == Number(1) and "writeErrors" not in step.expect.fields,
                "successful catalog statement")
        if cmd == "createIndexes":
            counts = {"numIndexesAfter": IfPresent(step.expect.fields["numIndexesAfter"])}
            created = not existed
            if existed:
                counts["numIndexesBefore"] = IfPresent(step.expect.fields["numIndexesBefore"])
                if not self.public.state.catalog.exists:
                    # The namespace exists only in this transaction. Check the
                    # optional field's type and the command-level attribution
                    # separately from the visibility and rollback requirements.
                    rules.append("txn.catalog_attribution")
                    created = Kind.BOOLEAN
                    flag = Contains({"createdCollectionAutomatically": IfPresent(False)})
                    step = replace(step, review=SourceReview("txn.catalog_automatic", flag))
            step = replace(step, expect=ok(createdCollectionAutomatically=IfPresent(created), **counts))
        require(self.private.state.catalog.exists and not self.private.state.live, "complete statement on new collection")
        self.steps.append(replace(step, rules=(*step.rules, *rules), request={**step.request, **params}))

    def finish(self, commit):
        require(type(commit) is bool and not self.ended and (self.private.steps or self.rejected)
                and (self.server_aborted or not (self.rejected and commit)), "one terminal operation")
        self.ended = True
        self.observe()
        command, rule = ("commitTransaction", "txn.commit") if commit else ("abortTransaction", "txn.abort")
        request = {command: 1, **self.tx.fields(self.session), "writeConcern": {"w": "majority"}, "$db": "admin"}
        result = ok()
        if self.server_aborted:
            rule = "txn.catalog_gone"
            result = fail(251)
        elif self.rejected:
            rule = "txn.catalog_cleanup"
            result = OneOf((ok(), fail(251)))
        self.steps.append(Step(("wire.frame", "wire.body", rule, "txn.write_level"), request, result))
        if commit and not self.rejected:
            self.public.state = self.private.state
        self.observe()
        self.sessions.manage("endSessions", self.session)
        return replace(self.sessions.finish(), name=self.name)


def histories():
    for commit in (True, False):
        suffix = "_commit" if commit else "_abort"
        for initial in ("implicit_index", "explicit", "repeat", "existing_index", "existing_collection",
                        "existing_rollback"):
            existing = initial.startswith("existing_")
            m = CatalogTransaction(initial + suffix, existing=existing, indexed=initial == "existing_index",
                                   populated=existing)
            if initial == "existing_rollback":
                m.issue(m.insert(2))
                m.issue(read(m.coll))
            if initial in ("explicit", "repeat", "existing_collection", "existing_rollback"):
                m.issue({"create": m.coll})
            if m.rejected:
                yield m.finish(commit)
                continue
            m.issue(m.index())
            if initial == "repeat":
                m.issue(m.index())
                m.issue(m.index(OTHER))
            m.issue(m.insert(2))
            m.issue(read(m.coll))
            yield m.finish(commit)
        for level in LEVELS:
            for op in ("insert", "update", "findAndModify"):
                m = CatalogTransaction(op + "_" + level + suffix, level)
                if op == "insert":
                    body = m.insert(1)
                elif op == "update":
                    body = {"update": m.coll, "updates": [{"q": {"_id": 1}, "u": {"$set": {"x": 1}},
                                                          "upsert": True}]}
                else:
                    body = {"findAndModify": m.coll, "query": {"_id": 1}, "update": {"$set": {"x": 1}},
                            "upsert": True, "new": True}
                m.issue(body)
                m.issue(read(m.coll))
                yield m.finish(commit)

    for level in LEVELS[1:]:
        for command in ("create", "createIndexes"):
            m = CatalogTransaction("reject_" + level + "_" + command, level)
            m.issue({"create": m.coll} if command == "create" else m.index())
            yield m.finish(False)
        m = CatalogTransaction("reject_late_" + level, level)
        m.issue(m.insert(1))
        m.issue(m.index())
        yield m.finish(False)

    for initial in ("empty", "populated", "mixed", "implicit_data", "explicit_data"):
        existing = initial in ("empty", "populated", "mixed")
        m = CatalogTransaction("reject_" + initial, existing=existing, populated=initial == "populated",
                               indexed=initial == "mixed")
        if initial == "explicit_data":
            m.issue({"create": m.coll})
        if not existing:
            m.issue(m.insert(1))
        m.issue(m.index(INDEX, OTHER) if initial == "mixed" else m.index())
        yield m.finish(False)

    for command in ("listCollections", "listIndexes"):
        m = CatalogTransaction("reject_" + command, existing=True, indexed=True)
        m.issue(m.insert(1))
        m.issue(m.listing() if command == "listCollections" else {command: m.coll})
        yield m.finish(False)
