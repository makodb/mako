"""Qualified user-defined roles and current privileges on an existing connection."""

from dataclasses import replace

from .admission import REJECT
from .client import ClientHistory, ComparedCall
from .model import Model
from .replica import SECURE
from .secure import Access, SHA256
from .terms import Bag, Bind, Contains, FreshPassword, History, Kind, Number, Ref, Step, fail, ok, require

SUITE = "qualified-roles"
LEFT, RIGHT = "qualified_left", "qualified_right"
DBS = (LEFT, RIGHT)
FIRST, SECOND = (LEFT, "view"), (RIGHT, "view")
BRANCH, ROOT = ("admin", "qualified_branch"), ("admin", "qualified_combined")
SUBJECT = {"user": "reader", "db": LEFT}
COLLECTION = "reports"


def qualified(keys):
    return [{"role": name, "db": db} for db, name in sorted(keys)]


def privileges(databases):
    return [{"resource": {"db": db, "collection": COLLECTION}, "actions": ["find"]} for db in sorted(databases)]


class Graph:
    """Keys are (database, role). Each grant is find on one named collection."""

    def __init__(self):
        self.parents = {}
        self.grants = {}
        self.direct = set()

    def closure(self, roots):
        pending, result = set(roots), set()
        while pending:
            key = pending.pop()
            require(key in self.parents, "existing qualified role")
            result.add(key)
            pending.update(self.parents[key] - result)
        return result

    def effective(self, keys):
        return set().union(*(self.grants[key] for key in keys))

    def change(self, command, key, refs, grants=()):
        db, name = key
        require(db in (*DBS, "admin") and name and set(grants) <= set(DBS), "role domain")
        require(len(refs) == len(set(refs)) and set(refs) <= self.parents.keys(), "known distinct parents")
        creating = command == "createRole"
        require(creating == (key not in self.parents) and (creating or not grants), "create or edit")
        candidate = set(refs)
        if command in ("grantRolesToRole", "revokeRolesFromRole"):
            require(refs, "nonempty role edit")
            current = self.parents[key]
            candidate = current | candidate if command == "grantRolesToRole" else current - candidate
        else:
            require(creating or command == "updateRole", "supported role mutation")
        if db != "admin" and any(other != db for other, _ in candidate):
            return False
        if key in self.closure(candidate):
            return False
        if creating:
            require(db == "admin" or set(grants) <= {db}, "local grant")
            self.grants[key] = set(grants)
        self.parents[key] = candidate
        return True

    def remove(self, keys):
        require(keys <= self.parents.keys(), "drop named roles once")
        for key in keys:
            del self.parents[key], self.grants[key]
        for refs in self.parents.values():
            refs.difference_update(keys)
        self.direct.difference_update(keys)

    def row(self, key):
        direct = self.parents[key]
        reachable = self.closure(direct)
        return Contains({**qualified([key])[0], "isBuiltin": False, "roles": Bag(qualified(direct)),
                         "inheritedRoles": Bag(qualified(reachable)),
                         "privileges": Bag(privileges(self.grants[key])),
                         "inheritedPrivileges": Bag(privileges(self.effective(reachable | {key})))})


class Scenario(Access):
    def __init__(self, driver):
        super().__init__(replica=driver)
        self.graph = Graph()
        self.steps = []
        self.observed = False
        if driver:
            self.bootstrap()

    def catalog(self, rule, db, cmd, result, allowed=True):
        if self.replica:
            self.slot = 0
            self.send("client.qualified_" + rule, db, cmd, result, allowed=allowed)
        else:
            rules = ("wire.frame", "wire.body", "role.qualified_" + rule)
            self.steps.append(Step(rules, {**cmd, "$db": db}, result))

    def edit(self, command, key, refs=(), grants=()):
        cmd = {command: key[1], "roles": qualified(refs)}
        if command == "createRole":
            cmd["privileges"] = privileges(grants)
        valid = self.graph.change(command, key, refs, grants)
        self.catalog("edges" if valid else "reject", key[0], cmd, ok() if valid else REJECT, valid)

    def setup(self):
        for key in FIRST, SECOND:
            self.edit("createRole", key, grants=[key[0]])
        self.edit("createRole", (RIGHT, "extra"))
        self.edit("createRole", BRANCH, [FIRST, SECOND])
        self.edit("createRole", ROOT, [BRANCH, FIRST])
        self.graph.direct = {ROOT, FIRST, SECOND}
        self.catalog("account", LEFT, {"createUser": SUBJECT["user"], "roles": qualified(self.graph.direct),
                     "pwd": FreshPassword(), "mechanisms": [SHA256]}, ok())
        if not self.replica:
            return
        self.tables = {db: Model("qualified", COLLECTION, db, profile="replica") for db in DBS}
        observer = qualified([(db, "readWrite") for db in DBS])
        self.send("client.qualified_seed", LEFT, {"createUser": "writer", "roles": observer,
                  "pwd": FreshPassword(), "mechanisms": [SHA256]}, ok())
        self.login(LEFT, "writer", slot=2)
        for db, table in self.tables.items():
            cmd = {"insert": COLLECTION, "documents": [{"_id": 1, "source": db}]}
            table.issue(cmd)
            self.send("client.qualified_seed", db, cmd, table.steps[-1].expect)
        self.login(LEFT, SUBJECT["user"], slot=1)

    def membership(self, grant, refs):
        require(refs and set(refs) <= self.graph.parents.keys(), "known user roles")
        command = "grantRolesToUser" if grant else "revokeRolesFromUser"
        self.catalog("account", LEFT, {command: SUBJECT["user"], "roles": qualified(refs)}, ok())
        change = self.graph.direct.update if grant else self.graph.direct.difference_update
        change(refs)

    def snapshot(self):
        graph = self.graph
        keys = sorted(graph.parents)
        self.catalog("graph", "admin", {"rolesInfo": qualified(keys), "showPrivileges": True},
                     ok(roles=Bag([graph.row(k) for k in keys])))
        direct = Bag(qualified(graph.direct))
        reachable = graph.closure(graph.direct)
        inherited = Bag(qualified(reachable))
        readable = graph.effective(reachable)
        grants = Bag(privileges(readable))
        identity = Ref("reader_id") if self.observed else Bind("reader_id", Kind.UUID, fresh=True)
        user = Contains({**SUBJECT, "_id": LEFT + ".reader", "userId": identity,
                         "mechanisms": [SHA256], "roles": direct, "inheritedRoles": inherited,
                         "inheritedPrivileges": grants}, ("credentials", "pwd"))
        self.catalog("metadata", LEFT, {"usersInfo": SUBJECT["user"], "showPrivileges": True,
                     "showCredentials": False}, ok(users=[user]))
        self.observed = True
        if not self.replica:
            return
        self.slot = 1

        def status(roles):
            return ok(authInfo=Contains({"authenticatedUsers": [SUBJECT], "authenticatedUserRoles": roles,
                                         "authenticatedUserPrivileges": grants}))

        self.send("client.cursor_role_state", "admin", {"connectionStatus": 1, "showPrivileges": True},
                  status(inherited))
        if reachable != graph.direct:
            call = self.calls[-1]
            other = replace(call.expect, fields={**call.expect.fields, "reply": status(direct)})
            self.calls[-1] = ComparedCall.alongside(call, "client.cursor_role_direct", other)
        for db, table in self.tables.items():
            cmd = {"find": COLLECTION, "filter": {}}
            if db in readable:
                table.issue(cmd)
                self.send("client.secure_allow", db, cmd, table.steps[-1].expect)
            else:
                self.send("client.secure_deny", db, cmd, fail(13), allowed=False)

    def local_roles(self, db):
        self.catalog("graph", db, {"rolesInfo": 1, "showPrivileges": True},
                     ok(roles=Bag([self.graph.row(k) for k in sorted(self.graph.parents) if k[0] == db])))

    def drop(self, db, role=None):
        if role:
            keys = {(db, role)}
            self.catalog("drop", db, {"dropRole": role}, ok())
        else:
            keys = {k for k in self.graph.parents if k[0] == db}
            self.catalog("drop", db, {"dropAllRolesFromDatabase": 1}, ok(n=Number(len(keys), True)))
        self.graph.remove(keys)
        self.local_roles(db)
        self.snapshot()

    def finish(self):
        self.setup()
        self.snapshot()
        for cmd, target, refs in (
            ("createRole", (LEFT, "foreign"), [SECOND]),
            ("updateRole", FIRST, [SECOND]),
            ("grantRolesToRole", FIRST, [SECOND]),
            ("grantRolesToRole", BRANCH, [ROOT]),
        ):
            self.edit(cmd, target, refs)
            if cmd == "createRole":
                self.local_roles(target[0])
            self.snapshot()
        self.membership(False, [FIRST, SECOND])
        self.snapshot()
        self.edit("revokeRolesFromRole", BRANCH, [FIRST])
        self.snapshot()
        self.edit("updateRole", ROOT, [BRANCH])
        self.snapshot()
        self.edit("grantRolesToRole", BRANCH, [FIRST])
        self.snapshot()
        self.membership(True, [FIRST, SECOND])
        self.snapshot()
        self.drop(LEFT, "view")
        self.edit("createRole", FIRST, grants=[LEFT])
        self.snapshot()
        self.edit("grantRolesToRole", ROOT, [FIRST])
        self.snapshot()
        self.drop(RIGHT)
        self.drop(RIGHT)
        self.catalog("flush", "admin", {"invalidateUserCache": 1}, ok())
        self.snapshot()
        if self.replica:
            return ClientHistory("driver-qualified_roles", tuple(self.calls), SECURE)
        self.steps.append(Step(("wire.frame", "wire.body", "user.drop"),
                               {"dropUser": SUBJECT["user"], "$db": LEFT}, ok()))
        for db, role in ROOT, BRANCH, FIRST:
            self.steps.append(Step(("wire.frame", "wire.body", "role.drop"),
                                   {"dropRole": role, "$db": db}, ok()))
        return History("qualified_roles", tuple(self.steps))
