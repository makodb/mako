"""Membership and inherited grants between two one-row cursor batches."""

from dataclasses import replace

from .client import ClientHistory, ComparedCall
from .replica import SECURE
from .secure import ADMIN
from .session_access import CursorOwners, OWNERS
from .terms import Bag, Contains, Kind, Long, Ref, fail, ok, require

SUITE = "cursor-roles"
CASES = ("membership", "regrant", "alternate", "parent", "privilege", "replace", "unrelated", "restore_path")


class Membership(CursorOwners):
    def __init__(self):
        super().__init__(replica=True)
        self.bootstrap()
        users = self.accounts
        roles = users.roles
        for name in ("source", "independent"):
            self.administer(roles.write, "createRole", name, roles=[], privileges=[roles.resource("reports", "find")])
        self.administer(roles.write, "createRole", "derived", roles=["source"],
                        privileges=[roles.resource("reports", "insert")])
        self.administer(users.create, OWNERS[1], roles=["derived"])
        self.administer(users.create, OWNERS[2], roles=["independent"])
        self.snapshot()
        for slot, owner in OWNERS.items():
            self.login(users.database, owner, slot)
            self.identify()
            if slot == 1:
                self.operation({"insert": "reports", "documents": [{"_id": i} for i in (3, 1, 2)]})
            self.open_cursor()

    def snapshot(self):
        self.slot, self.principal = 0, ADMIN
        users = self.accounts
        for owner in OWNERS.values():
            users.info(owner, showPrivileges=True, showCredentials=False)
            step = users.roles.steps[-1]
            request = dict(step.request)
            db = request.pop("$db")
            self.send("client.cursor_role_catalog", db, request, step.expect)

    def identify(self):
        users = self.accounts
        roles = users.catalog[self.principal].roles
        reachable = users.roles.ancestors(roles)
        effective = users.roles.effective(reachable)
        self.grants = set(effective.grants)

        def expected(memberships):
            info = {"authenticatedUsers": [users.ref(self.principal)],
                    "authenticatedUserRoles": Bag([users.roles.ref(n) for n in sorted(memberships)]),
                    "authenticatedUserPrivileges": effective}
            return ok(authInfo=Contains(info))

        self.send("client.cursor_role_state", "admin", {"connectionStatus": 1, "showPrivileges": True},
                  expected(reachable))
        if reachable != roles:
            current = self.calls[-1].expect
            direct = replace(current, fields={**current.fields, "reply": expected(roles)})
            self.calls[-1] = ComparedCall.alongside(self.calls[-1], "client.cursor_role_direct", direct)

    def edit(self, command, name, **opts):
        self.slot, self.principal = 0, ADMIN
        users = self.accounts
        if command in ("revokeRolesFromUser", "grantRolesToUser"):
            self.administer(users.write, command, name, **opts)
        else:
            users.roles.write(command, name, **opts)
            step = users.roles.steps[-1]
            request = dict(step.request)
            db = request.pop("$db")
            self.send("client.cursor_role_edit", db, request, step.expect)

    def change(self, case):
        require(case in CASES, "known cursor role schedule")
        roles = self.accounts.roles
        if case in ("membership", "regrant", "alternate"):
            if case == "alternate":
                self.edit("grantRolesToUser", OWNERS[1], roles=["independent"])
            self.edit("revokeRolesFromUser", OWNERS[1], roles=["derived"])
            if case == "regrant":
                self.edit("grantRolesToUser", OWNERS[1], roles=["derived"])
        elif case in ("parent", "restore_path"):
            self.edit("revokeRolesFromRole", "derived", roles=["source"])
            if case == "restore_path":
                self.edit("grantRolesToRole", "derived", roles=["source"])
        elif case == "replace":
            self.edit("updateRole", "source", privileges=[roles.resource("different", "find")])
        elif case == "unrelated":
            self.edit("revokePrivilegesFromRole", "derived", privileges=[roles.resource("reports", "insert")])
        else:
            self.edit("revokePrivilegesFromRole", "source", privileges=[roles.resource("reports", "find")])

    def continue_owner(self, slot):
        self.slot, self.principal = slot, OWNERS[slot]
        users = self.accounts
        roles = users.catalog[self.principal].roles
        effective = users.roles.effective(users.roles.ancestors(roles))
        self.grants = set(effective.grants)
        allowed = ("reports", "find") in self.grants
        cmd = {"getMore": Ref("cursor" + str(slot)), "collection": "reports", "batchSize": Long(1)}
        if allowed:
            self.cursor_call("cursor_next", "client.cursor_role_kept",
                             {"advanced": True, "row": self.data.state.data[2]}, cmd=cmd)
            self.cursor_call("cursor_error_document", "client.owner_error",
                             {"failed": False}, absent=("message", "reply"))
        else:
            self.cursor_call("cursor_next", "client.cursor_role_lost", {"advanced": False}, cmd=cmd, absent=("row",))
            self.cursor_call("cursor_error_document", "client.cursor_role_denied",
                             {"failed": True, "message": Kind.NONEMPTY, "reply": fail(13)})
        self.identify()
        self.read()

    def finish(self, case):
        self.change(case)
        self.snapshot()
        for slot in OWNERS:
            self.continue_owner(slot)
        return ClientHistory("driver-cursor_roles_" + case, tuple(self.calls), SECURE)


def clients():
    for name in CASES:
        yield Membership().finish(name)
