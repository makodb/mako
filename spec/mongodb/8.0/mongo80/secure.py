"""Authorization as a projection of the disposable user and local role catalogs."""

from dataclasses import replace

from .client import Call, ClientHistory
from .model import Model
from .terms import Bag, Contains, FreshPassword, Kind, fail, ok, require
from .users import SHA256, Users

OPEN = "mongoc_client_new_from_uri_with_error"
ADMIN = "steward"


def handshake():
    model = Model("secure_hello", "unused", "admin")
    model.issue({"hello": 1})
    step, = model.finish().steps
    return replace(model.finish(), profile="secure", steps=(replace(step, rules=(*step.rules, "wire.tls")),))


class Access:
    def __init__(self, *, replica=False):
        self.accounts = Users("secure")
        self.data = Model("secure", "reports", self.accounts.database)
        self.principal = None
        self.grants = set()
        self.calls = []
        self.replica = replica
        self.slot = 0

    def record(self, call):
        if self.slot:
            call = replace(call, request={**call.request, "clientSlot": self.slot})
        self.calls.append(call)

    def send(self, rule, database, cmd, reply, *, allowed=True):
        name = next(iter(cmd))
        request = {"api": "mongoc_client_command_simple", "database": database, "command": cmd}
        hidden = name == "createUser"
        observed = {**cmd, "$readPreference": {"mode": "primaryPreferred"}} if self.replica else cmd
        absent = tuple(k for k in ("readConcern", "$readPreference", "writeConcern") if k not in observed)
        event = {"name": name, "database": database, "command": {} if hidden else Contains(observed, absent)}
        result = {"success": allowed, "reply": reply, "events": [event]}
        if not allowed:
            result["error"] = Kind.NONEMPTY
        expected = Contains(result, ("error",) if allowed else ())
        rules = (rule, "client.redact_user" if hidden else "client.monitor")
        if self.replica and not hidden:
            rules += ("client.secure_direct",)
        self.record(Call(rules, name, request, expected))

    def bootstrap(self):
        require(not self.calls, "first user on an empty deployment")
        self.send("client.local_admin", "admin", {"createUser": ADMIN, "pwd": FreshPassword(),
                  "mechanisms": [SHA256], "roles": ["userAdminAnyDatabase"]}, ok())
        self.connect(ADMIN)

    def login(self, database, name, slot=0, *, default=False):
        self.slot = slot
        request = {"api": OPEN, "authSource": database, "username": name}
        if not default:
            request["authMechanism"] = SHA256
        self.record(Call(("client.secure_connect",), None, request,
                         Contains({"success": True, "events": []}, ("error",))))
        self.principal = name
        self.grants = set()

    def connect(self, name, *, default=False, slot=0):
        admin = name == ADMIN
        users = self.accounts
        require(self.calls and (admin or name in users.catalog), "registered principal")
        database = "admin" if admin else users.database
        self.login(database, name, slot, default=default)
        status = {"connectionStatus": 1}
        info = {"authenticatedUsers": [{"user": name, "db": database}]}
        privileges = "authenticatedUserPrivileges"
        if admin:
            info["authenticatedUserRoles"] = Bag([{"role": "userAdminAnyDatabase", "db": database}])
        else:
            status["showPrivileges"] = True
            roles = users.catalog[name].roles
            info["authenticatedUserRoles"] = Bag([users.roles.ref(k) for k in sorted(roles)])
            info[privileges] = users.roles.effective(users.roles.ancestors(roles))
            self.grants = set(info[privileges].grants)
        self.send("client.secure_identity", "admin", status,
                  ok(authInfo=Contains(info, (privileges,) if admin else ())))

    def administer(self, change, *args, **options):
        require(self.principal == ADMIN, "account administrator")
        change(*args, **options)
        step = self.accounts.roles.steps[-1]
        command = dict(step.request)
        db = command.pop("$db")
        self.send("client.secure_catalog", db, command, step.expect)

    def operation(self, cmd):
        require(self.principal in self.accounts.catalog, "ordinary user")
        action = next(iter(cmd))
        require(action in ("insert", "find"), "collection access")
        allowed = (cmd[action], action) in self.grants
        if allowed:
            self.data.issue(cmd)
            result = self.data.steps[-1].expect
        else:
            result = fail(13)
        self.send("client.secure_allow" if allowed else "client.secure_deny", self.accounts.database,
                  cmd, result, allowed=allowed)

    def insert(self, identity):
        self.operation({"insert": "reports", "documents": [{"_id": identity, "owner": self.principal}]})

    def read(self):
        self.operation({"find": "reports", "filter": {}, "sort": {"_id": 1}})


def reader_with_row():
    """Prepare a read-only connection and witness the writer's one committed row."""
    a = Access()
    users = a.accounts
    roles = users.roles
    a.bootstrap()
    for name, action in (("view", "find"), ("contribute", "insert")):
        a.administer(roles.write, "createRole", name, roles=[], privileges=[roles.resource("reports", action)])
    a.administer(users.create, "writer", roles=["contribute"])
    a.administer(users.create, "reader", roles=["view"])
    a.connect("writer")
    a.insert(1)
    a.connect("reader")
    require(a.grants == {("reports", "find")}, "read on one collection only")
    a.read()
    return a


def clients():
    access = Access()
    users = access.accounts
    roles = users.roles
    access.bootstrap()
    for name, action in (("view", "find"), ("contribute", "insert")):
        access.administer(roles.write, "createRole", name, roles=[],
                          privileges=[roles.resource("reports", action)])
    access.administer(users.create, "writer", roles=["view", "contribute"])
    access.administer(users.create, "reader", roles=["view"])
    access.connect("writer", default=True)
    access.insert(1)
    access.read()
    access.connect("reader")
    access.read()
    access.operation({"find": "private", "filter": {}})
    access.insert(2)
    access.read()
    access.connect(ADMIN)
    access.administer(users.write, "grantRolesToUser", "reader", roles=["contribute"])
    access.connect("reader")
    access.insert(2)
    access.read()
    access.connect(ADMIN)
    access.administer(users.write, "revokeRolesFromUser", "reader", roles=["contribute"])
    access.connect("reader")
    access.insert(3)
    access.read()
    yield ClientHistory("driver-secure", tuple(access.calls), "secure")
