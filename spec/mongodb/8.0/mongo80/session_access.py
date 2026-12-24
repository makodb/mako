"""Two live authenticated cursors and a user with explicit cluster privileges."""

from hashlib import sha256

from . import replica
from .client import Call, ClientHistory, ComparedCall
from .query import fields
from .secure import Access, ADMIN, SHA256
from .sessions import LIST_ONLY
from .terms import Binary, Bind, Contains, FreshPassword, Kind, Long, NamespaceIn, Ref, SessionRows, fail, ok, require


KILL = "killAnySession"
LIST = "listSessions"
IMPERSONATE = "impersonate"
DIRECT = "killAllSessions"
PATTERN = "killAllSessionsByPattern"
OWNERS = {1: "author", 2: "reviewer"}


def account_uid(user, db):
    require(all(type(s) is str and s.isascii() and s.isidentifier() for s in (user, db)), "simple account components")
    return Binary(sha256((user + "@" + db).encode("ascii")).digest())


def selection(users, command, *, published=False):
    """Derive session scope before looking at any cursor result."""
    require(type(command) is dict and len(command) == 1, "one session command")
    name, patterns = next(iter(command.items()))
    require(name in (PATTERN, DIRECT) and type(patterns) is list and patterns,
            "explicit foreign session selector")
    selected = set()
    for pattern in patterns:
        if name == DIRECT:
            pattern = {"users": [pattern]}
        require(type(pattern) is dict and len(pattern) == 1, "one selector per pattern")
        key, items = next(iter(pattern.items()))
        if name == PATTERN and key == "uid":
            require(type(items) is Binary and items.subtype == 0 and len(items.data) == 32, "binary owner")
            selected.update(owner for owner in users.catalog if account_uid(owner, users.database) == items)
            continue
        require(key in ("users", "roles") and type(items) is list and items, "owners or direct roles")
        for item in items:
            fields(item, [key[:-1], "db"])
        if name == PATTERN and not published:
            # The IDL classifies users/roles as impersonation information.
            # Without lsid or uid the matcher has no identity constraint.
            selected.update(users.catalog)
            continue
        for owner, account in users.catalog.items():
            if (key == "users" and users.ref(owner) in items or
                    key == "roles" and any(users.roles.ref(r) in items for r in account.roles)):
                selected.add(owner)
    return selected


class CursorOwners(Access):
    def cursor_call(self, method, rule, result, *, request=None, cmd=None, absent=()):
        require(self.slot in OWNERS, "authenticated cursor owner")
        events = []
        rules = [rule]
        command = None
        if cmd:
            command = next(iter(cmd))
            rules.extend(("client.monitor", "client.owner_session"))
            label = "session" + str(self.slot)
            session = Bind(label, Kind.UUID4, fresh=True) if command == "find" else Ref(label)
            observed = Contains({**cmd, "lsid": {"id": session}}, ("txnNumber",))
            events.append({"name": command, "database": self.accounts.database, "command": observed})
        self.record(Call(tuple(rules), command, {"api": "mongoc_" + method, **(request or {})},
                         Contains({**result, "events": events}, ("error", *absent))))

    def open_cursor(self):
        require(("reports", "find") in self.grants and len(self.data.state.data) == 3, "readable test rows")
        order = {"_id": 1}
        self.cursor_call("collection_find_with_opts", "client.window_open", {"success": True},
                         request={"collection": "reports", "database": self.accounts.database,
                                  "filter": {}, "keepCursor": True, "opts": {"sort": order}})
        self.cursor_call("cursor_set_batch_size", "client.window_size", {}, request={"batchSize": 1})
        self.cursor_call("cursor_get_batch_size", "client.window_size", {"batchSize": Long(1)})
        self.cursor_call("cursor_next", "client.window_find", {"advanced": True, "row": self.data.state.data[1]},
                         cmd={"find": "reports", "filter": {}, "sort": order, "batchSize": Long(1)})
        handle = Bind("cursor" + str(self.slot), Kind.LIVE_CURSOR, fresh=True)
        self.cursor_call("cursor_get_id", "client.window_id", {"id": handle})


class SessionAccess(CursorOwners):
    def __init__(self, actions):
        super().__init__(replica=True)
        require(actions and set(actions) <= {KILL, IMPERSONATE, LIST}, "session management actions")
        self.actions = set(actions)
        self.bootstrap()
        users = self.accounts
        roles = users.roles
        for role, grants in (("contributor", ("insert", "find")), ("reader", ("find",))):
            self.administer(roles.write, "createRole", role, roles=[],
                            privileges=[roles.resource("reports", *grants)])
        self.administer(users.create, OWNERS[1], roles=["contributor"])
        self.administer(users.create, OWNERS[2], roles=["reader"])
        require(self.principal == ADMIN, "administrator required")
        privilege = {"resource": {"cluster": True}, "actions": sorted(self.actions)}
        self.send("client.session_cluster", "admin", {"createRole": "interrupt", "roles": [],
                  "privileges": [privilege]}, ok())
        self.send("client.session_cluster", "admin", {"createUser": "operator", "pwd": FreshPassword(),
                  "mechanisms": [SHA256], "roles": ["interrupt"]}, ok())
        for slot, owner in OWNERS.items():
            self.connect(owner, slot=slot)
            if ("reports", "insert") in self.grants:
                self.operation({"insert": "reports", "documents": [{"_id": i} for i in (3, 1, 2)]})
            self.open_cursor()
        self.login("admin", "operator")
        identity = Contains({"authenticatedUsers": [{"user": self.principal, "db": "admin"}],
                             "authenticatedUserRoles": [{"role": "interrupt", "db": "admin"}]},
                            ("authenticatedUserPrivileges",))
        self.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=identity))

    def advance(self, slot, closed, compare_survival=False):
        self.slot = slot
        args = {"getMore": Ref("cursor" + str(slot)), "collection": "reports", "batchSize": Long(1)}
        if closed:
            self.cursor_call("cursor_next", "client.owner_closed", {"advanced": False}, cmd=args, absent=("row",))
            if compare_survival:
                call = self.calls[-1]
                public = Contains({"advanced": True, "row": self.data.state.data[2]}, ("error",))
                self.calls[-1] = ComparedCall.alongside(call, "client.pattern_survives", public)
            self.cursor_call("cursor_error_document", "client.owner_error",
                             {"failed": True, "message": Kind.NONEMPTY, "reply": fail(43)})
        else:
            self.cursor_call("cursor_next", "client.owner_continues",
                             {"advanced": True, "row": self.data.state.data[2]}, cmd=args)
            self.cursor_call("cursor_error_document", "client.owner_error",
                             {"failed": False}, absent=("message", "reply"))

    def interrupt(self, name, command):
        require(self.slot == 0 and self.principal == "operator", "separate session administrator")
        selected = selection(self.accounts, command)
        context = any("roles" in item or "users" in item for item in command.get(PATTERN, ()))
        required = {KILL, IMPERSONATE} if context else {KILL}
        allowed = required <= self.actions
        rule = "client.owner_direct"
        if PATTERN in command:
            rule = "client.owner_pattern" if context else "client.owner_uid"
        self.send(rule if allowed else "client.owner_denied", "admin", command,
                  ok() if allowed else fail(13), allowed=allowed)
        closed = selected if allowed else set()
        public = selection(self.accounts, command, published=True) if allowed else set()
        for slot, owner in sorted(OWNERS.items(), key=lambda x: x[1] in public):
            self.advance(slot, owner in closed, owner in closed - public)
        return ClientHistory("driver-owner-" + name, tuple(self.calls), replica.SECURE)


def inventory():
    m = SessionAccess([LIST])
    identities = {slot: m.accounts.ref(name) for slot, name in OWNERS.items()}
    observed = set()

    def listing(caller, selector, stored=False):
        m.slot = caller
        everyone = selector.get("allUsers", False)
        users = selector.get("users", [])
        selected = {n for n, user in identities.items()
                    if everyone or user in users or not selector and n == caller}
        privileged = everyone or any(u != identities.get(caller) for u in users)
        allowed = not privileged or caller == 0 and LIST in m.actions
        stage = "$listSessions" if stored else "$listLocalSessions"
        db = "config" if stored else "admin"
        command = {"aggregate": "system.sessions" if stored else 1,
                   "pipeline": [{stage: selector}], "cursor": {}}
        if stored:
            command["pipeline"].append({"$match": {"_id.id": LIST_ONLY}})
        if not allowed:
            m.send("client.session_forbidden", db, command, fail(13), allowed=False)
            return
        if stored:
            rows, ns = [], "config.system.sessions"
            rule = "client.session_persistent"
        else:
            required = []
            for slot in sorted(selected):
                label = "owner" + str(slot)
                owner = Ref(label, Kind.BINARY) if slot in observed else Bind(label, Kind.BINARY, fresh=True)
                required.append((Ref("session" + str(slot)), owner))
                observed.add(slot)
            rows = SessionRows(tuple(required), everyone) if required else []
            ns = NamespaceIn("admin")
            rule = "client.session_observer" if caller == 0 else "client.session_self"
        m.send(rule, db, command, ok(cursor=Contains({"ns": ns, "id": Long(0), "firstBatch": rows})))

    for stored in (False, True):
        for slot in OWNERS:
            listing(slot, {}, stored)
            listing(slot, {"users": [identities[slot]]}, stored)
            listing(slot, {"users": [identities[3 - slot]]}, stored)
            listing(slot, {"allUsers": True}, stored)
        for selected in ([identities[1]], [identities[2]], list(identities.values()),
                         [{**identities[1], "db": "elsewhere"}]):
            listing(0, {"users": selected}, stored)
        listing(0, {"allUsers": True}, stored)
    for slot in OWNERS:
        m.advance(slot, False, False)
    return ClientHistory("driver-session-inventory", tuple(m.calls), replica.SECURE)


def clients():
    direct = SessionAccess([KILL])
    yield direct.interrupt("direct", {DIRECT: [direct.accounts.ref(OWNERS[1])]})
    for label in ("uid", "uid-other-db"):
        model = SessionAccess([KILL])
        db = model.accounts.database if label == "uid" else "elsewhere"
        yield model.interrupt(label, {PATTERN: [{"uid": account_uid(OWNERS[2], db)}]})
    for key, value in (("users", OWNERS[1]), ("roles", "reader")):
        for label, actions in (("allowed", [KILL, IMPERSONATE]), ("different-db", [KILL, IMPERSONATE]),
                               ("no-impersonate", [KILL]), ("no-kill", [IMPERSONATE])):
            model = SessionAccess(actions)
            db = "elsewhere" if label == "different-db" else model.accounts.database
            selector = {key: [{key[:-1]: value, "db": db}]}
            yield model.interrupt(key + "-" + label, {PATTERN: [selector]})
        model = SessionAccess([KILL, IMPERSONATE])
        refs = ([model.accounts.ref(owner) for owner in OWNERS.values()] if key == "users" else
                [model.accounts.roles.ref(role) for role in ("contributor", "reader")])
        yield model.interrupt(key + "-both", {PATTERN: [{key: refs}]})
