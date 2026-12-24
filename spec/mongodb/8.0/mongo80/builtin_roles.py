"""Finite database roles, privilege projections and live authorization changes."""

from . import replica
from .client import ClientHistory
from .model import Model
from .secure import Access, SHA256
from .terms import Bag, Contains, FreshPassword, History, LocalActions, Long, Privileges, Step, fail, ok, require

SUITE = "builtin-roles"
DB, NEIGHBOR, COLLECTION = "catalog_staff", "catalog_adjacent", "reports"
ACTOR, OBSERVER = 1, 2
NAMES = ("read", "readWrite", "dbAdmin", "userAdmin", "dbOwner")
READ = frozenset(("changeStream", "collStats", "dbHash", "dbStats", "find", "killCursors",
                  "listCollections", "listIndexes", "listSearchIndexes", "planCacheRead"))
WRITE = READ | {"insert", "update", "remove", "createCollection", "createIndex", "dropIndex", "dropCollection"}
DB_ADMIN = frozenset(("collStats", "dbStats", "createCollection", "dropCollection", "dropDatabase", "createIndex",
                      "dropIndex", "listCollections", "listIndexes", "validate", "collMod"))
USER_ADMIN = frozenset(("createUser", "createRole", "grantRole", "revokeRole", "viewRole", "viewUser"))
ACTIONS = {"read": READ, "readWrite": WRITE, "dbAdmin": DB_ADMIN, "userAdmin": USER_ADMIN,
           "dbOwner": WRITE | DB_ADMIN | USER_ADMIN}
OBSERVED = (WRITE | DB_ADMIN | USER_ADMIN) - {"changeStream", "killCursors", "listSearchIndexes", "planCacheRead"}
SYSTEM = {"system.js": {"find", "insert", "update", "remove"}, "system.profile": {"find"}}


def reference(role, db=DB):
    require(role in NAMES, "application role")
    return {"role": role, "db": db}


def permits(roles, coll, action):
    require(set(roles) <= ACTIONS.keys(), "database built-ins only")
    if coll == "system.profile":
        require(action == "find", "profile access projection")
        return bool(roles & {"dbOwner", "dbAdmin"})
    if coll == "system.js":
        require(action in SYSTEM[coll], "stored functions projection")
        roles = roles & {"dbOwner", "readWrite", "read"}
    else:
        require(coll in ("", COLLECTION), "ordinary database projection")
    return any(action in ACTIONS[r] for r in roles)


def privileges(roles, db=DB):
    if not roles:
        return []
    if roles == {"read"}:
        return Privileges(db, tuple((c, a) for c in ("", "system.js") for a in sorted(READ)))
    domain = {(c, a) for c in ("", COLLECTION) for a in OBSERVED}
    domain.update((c, a) for c, actions in SYSTEM.items() for a in actions)
    grants = ((c, a) for c, a in domain if permits(roles, c, a))
    return LocalActions(db, tuple(sorted(domain)), tuple(sorted(grants)))


def info(role, db):
    result = {**reference(role, db), "isBuiltin": True, "inheritedPrivileges": privileges({role}, db)}
    if role == "read":
        result.update(roles=[], inheritedRoles=[], privileges=privileges({role}, db))
    return Contains(result)


def histories():
    for name in NAMES:
        db = "catalog_builtin_" + name
        cmd = {"rolesInfo": reference(name, db), "showPrivileges": True, "$db": db}
        rule = "role.read_release" if name == "read" else "role.builtin_actions"
        yield History("builtin_" + name, (Step(("wire.frame", "wire.body", rule), cmd, ok(roles=[info(name, db)])),))


def required(cmd):
    """Resolve the actions used by the exact command variants below."""
    name = next(iter(cmd))
    require(cmd[name] == COLLECTION, "application collection")
    if name in ("find", "aggregate", "count", "distinct"):
        if name == "aggregate":
            require(cmd.get("pipeline") == [{"$sort": {"_id": 1}}], "read-only pipeline")
        return {"find"}
    if name in ("update", "findAndModify"):
        statement = cmd if name == "findAndModify" else cmd["updates"][0]
        result = {"remove" if statement.get("remove") else "update"}
        if name == "findAndModify":
            result.add("find")
        if statement.get("upsert"):
            result.add("insert")
        return result
    actions = {"insert": "insert", "delete": "remove", "listIndexes": "listIndexes",
               "createIndexes": "createIndex", "dropIndexes": "dropIndex"}
    require(name in actions, "database access matrix")
    return {actions[name]}


class Application(Access):
    """Keep the administrator, application and independent observer in three C client slots."""

    def __init__(self, roles):
        super().__init__(replica=True)
        self.memberships = set(roles)
        self.tables = {db: Model("builtin", COLLECTION, db, profile="replica") for db in (DB, NEIGHBOR)}
        self.bootstrap()
        self.observer = [reference("readWrite", db) for db in self.tables]
        for name, entries in (("subject", self.assigned()), ("observer", self.observer)):
            self.send("client.builtin_setup", DB, {"createUser": name, "roles": entries, "pwd": FreshPassword(),
                      "mechanisms": [SHA256]}, ok())
        self.login(DB, "observer", slot=OBSERVER)
        self.identify(OBSERVER)
        for db in self.tables:
            self.command({"insert": COLLECTION, "documents": [{"_id": 1, "v": 2 if db == DB else 7}]},
                         db, slot=OBSERVER)
        self.login(DB, "subject", slot=ACTOR)
        self.identify(ACTOR)

    def assigned(self):
        return [reference(name) for name in sorted(self.memberships)]

    def identify(self, slot, *, detail=False):
        self.slot = slot
        actor = slot == ACTOR
        name, entries = ("subject", self.assigned()) if actor else ("observer", self.observer)
        status = {"connectionStatus": 1}
        auth = {"authenticatedUsers": [{"user": name, "db": DB}], "authenticatedUserRoles": Bag(entries)}
        key = "authenticatedUserPrivileges"
        if detail:
            require(actor, "subject privileges")
            auth[key] = privileges(self.memberships)
            status["showPrivileges"] = True
        info = Contains(auth, () if detail else (key,))
        self.send("client.builtin_grants" if detail else "client.builtin_identity", "admin", status, ok(authInfo=info))

    def change(self, role, grant):
        self.slot = 0
        require(type(grant) is bool and (role in self.memberships) != grant, "effective membership change")
        cmd = "grantRolesToUser" if grant else "revokeRolesFromUser"
        self.send("client.builtin_change", DB, {cmd: "subject", "roles": [reference(role)]}, ok())
        if grant:
            self.memberships.add(role)
        else:
            self.memberships.remove(role)

    def command(self, cmd, db=DB, *, slot=ACTOR):
        self.slot = slot
        require(slot in (ACTOR, OBSERVER) and db in self.tables, "known database and application")
        roles = {"readWrite"} if slot == OBSERVER else self.memberships if db == DB else set()
        actions = required(cmd)
        allowed = all(permits(roles, COLLECTION, a) for a in actions)
        reply = fail(13)
        if allowed:
            model = self.tables[db]
            model.issue(cmd)
            reply = model.steps[-1].expect
            require(not model.state.live, "complete reply")
        name = next(iter(cmd))
        kind = "index" if name.endswith("Indexes") else "data"
        verdict = "allow" if allowed else "deny"
        self.send(f"client.builtin_{kind}_{verdict}", db, cmd, reply, allowed=allowed)
        return allowed

    def read(self, db=DB, *, slot=ACTOR):
        return self.command({"find": COLLECTION, "filter": {}, "sort": {"_id": 1}}, db, slot=slot)

    def mutate(self, cmd, db=DB):
        allowed = self.command(cmd, db)
        self.read(db, slot=OBSERVER)
        return allowed

    def indexes(self):
        show = {"listIndexes": COLLECTION}
        create = {"createIndexes": COLLECTION, "indexes": [{"key": {"v": 1}, "name": "by_value"}]}
        created = self.command(create)
        self.command(show, slot=OBSERVER)
        if not created:
            self.command(create, slot=OBSERVER)
        self.command(show)
        self.command({"dropIndexes": COLLECTION, "index": "by_value"})
        self.command(show, slot=OBSERVER)

    def system(self, name):
        require(name in SYSTEM, "empty system collection")
        self.slot = ACTOR
        allowed = permits(self.memberships, name, "find")
        reply = ok(cursor=Contains({"id": Long(0), "ns": DB + "." + name, "firstBatch": []})) if allowed else fail(13)
        self.send("client.builtin_system", DB, {"find": name, "filter": {}}, reply, allowed=allowed)

    def role(self, name):
        self.slot = ACTOR
        allowed = name in self.memberships or permits(self.memberships, "", "viewRole")
        result = Contains({**reference(name), "isBuiltin": True}, ("privileges", "inheritedPrivileges"))
        self.send("client.builtin_lookup", DB, {"rolesInfo": reference(name)},
                  ok(roles=[result]) if allowed else fail(13), allowed=allowed)

    def finish(self, name):
        return ClientHistory("driver-builtin_" + name, tuple(self.calls), replica.SECURE)


def insert(identity):
    return {"insert": COLLECTION, "documents": [{"_id": identity, "v": 11}]}


def ordinary(roles):
    app = Application(roles)
    app.read()
    app.command({"count": COLLECTION, "query": {"_id": 1}})
    app.command({"distinct": COLLECTION, "key": "v", "query": {}})
    app.command({"aggregate": COLLECTION, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {}})
    app.mutate(insert(2))
    app.mutate({"update": COLLECTION, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 3}}}]})
    app.mutate({"findAndModify": COLLECTION, "query": {"_id": 1}, "update": {"$inc": {"v": 5}}, "new": True})
    app.mutate({"delete": COLLECTION, "deletes": [{"q": {"_id": 1}, "limit": 1}]})
    app.read()
    app.read(NEIGHBOR)
    app.mutate(insert(3), NEIGHBOR)
    app.indexes()
    app.system("system.js")
    app.system("system.profile")
    for name in sorted(set(roles) | {"dbOwner"}):
        app.role(name)
    app.identify(ACTOR, detail=True)
    return app.finish("_".join(roles) or "empty")


def live():
    app = Application(["read"])
    app.read()
    app.mutate(insert(2))
    for role, grant, identity in (("readWrite", True, 2), ("read", False, 3),
                                  ("readWrite", False, 4), ("dbAdmin", True, 4),
                                  ("read", True, 4), ("dbAdmin", False, 4)):
        app.change(role, grant)
        app.read()
        app.mutate(insert(identity))
        app.command({"listIndexes": COLLECTION})
        app.identify(ACTOR, detail=True)
    return app.finish("live")


def clients():
    for roles in ((), *((r,) for r in NAMES), ("read", "dbAdmin"), ("readWrite", "userAdmin")):
        yield ordinary(roles)
    yield live()
