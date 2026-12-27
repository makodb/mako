"""Authorization changes visible through two authenticated routers."""

from dataclasses import dataclass, replace

from .client import Call, ClientHistory
from .replica import SECURE_ROUTER
from .secure import ADMIN, Access, SHA256
from .terms import Contains, FreshPassword, fail, ok, require, same_pattern

SUITE = "router-user-cache"
NAME = "driver-router_user_cache"
INTERVAL = 5
WINDOW = 15
READER = "catalog_reader"
ROLE = "database_listing"
GRANT = {"resource": {"cluster": True}, "actions": ["listDatabases"]}


@dataclass(frozen=True)
class RoutedCall(Call):
    router: int
    previous: Contains | None = None
    window: int = 0


@dataclass(frozen=True)
class Program(ClientHistory):
    refresh_seconds: int = INTERVAL


def identity(member, granted):
    require(not granted or member, "the single grant requires role membership")
    info = {"authenticatedUsers": [{"user": READER, "db": "admin"}],
            "authenticatedUserRoles": [{"role": ROLE, "db": "admin"}] if member else [],
            "authenticatedUserPrivileges": [GRANT] if granted else []}
    return ok(authInfo=Contains(info))


class Routers(Access):
    def __init__(self):
        super().__init__()
        self.router = 0
        self.member = True
        self.privilege = False
        self.bootstrap()
        self.send("client.cache_create", "admin", {"createRole": ROLE, "roles": [], "privileges": []}, ok())
        self.send("client.cache_create", "admin", {"createUser": READER, "roles": [ROLE],
                  "pwd": FreshPassword(), "mechanisms": [SHA256]}, ok())
        for self.router in (0, 1):
            if self.router:
                self.connect(ADMIN)
            self.login("admin", READER, 1)
            self.observe()

    def record(self, call):
        super().record(call)
        self.calls[-1] = RoutedCall(**vars(self.calls[-1]), router=self.router)

    def status(self):
        return identity(self.member, self.privilege and self.member)

    def observe(self, previous=None):
        self.slot = 1
        rule = "client.cache_wait" if previous else "client.cache_identity"
        self.send(rule, "admin", {"connectionStatus": 1, "showPrivileges": True}, self.status())
        if previous:
            call = self.calls[-1]
            old = replace(call.expect, fields={**call.expect.fields, "reply": previous})
            self.calls[-1] = replace(call, previous=old, window=WINDOW)
        for limited in False, True:
            cmd = {"listDatabases": 1, "nameOnly": True, "authorizedDatabases": limited,
                   "filter": {"name": "cache_absent"}}
            allowed = limited or self.member and self.privilege
            self.send("client.cache_list", "admin", cmd, ok(databases=[]) if allowed else fail(13), allowed=allowed)

    def edit(self, *, membership, grant, flush):
        old = self.status()
        self.router = self.slot = 0
        if membership:
            require(self.member != grant and self.privilege, "effective membership change")
            name = "grantRolesToUser" if grant else "revokeRolesFromUser"
            command = {name: READER, "roles": [ROLE]}
            self.member = grant
        else:
            require(self.privilege != grant and self.member, "effective role edit")
            name = "grantPrivilegesToRole" if grant else "revokePrivilegesFromRole"
            command = {name: ROLE, "privileges": [GRANT]}
            self.privilege = grant
        self.send("client.cache_edit", "admin", command, ok())
        self.observe()
        self.router = 1
        if flush:
            self.slot = 0
            self.send("client.cache_flush", "admin", {"invalidateUserCache": 1}, ok())
        self.observe(None if flush else old)
        # A second pass cannot use a previous definition on either router.
        self.observe()
        self.router = 0
        self.observe()


def history():
    pair = Routers()
    for flush in (True, False):
        pair.edit(membership=False, grant=True, flush=flush)
        pair.edit(membership=True, grant=False, flush=flush)
        pair.edit(membership=True, grant=True, flush=flush)
        pair.edit(membership=False, grant=False, flush=flush)
    return Program(NAME, tuple(pair.calls), SECURE_ROUTER)


def registered(plan):
    if (type(plan) is Program or plan.name == NAME or any(
            type(s) is RoutedCall or any(k.startswith("client.cache_") for k in s.rules)
            for s in plan.steps)):
        if not same_pattern(plan, history()):
            raise ValueError("invalid authenticated cache schedule")
        return True
    return False
