"""Independent user-defined role histories. No administrative data leaves the deployment."""

from dataclasses import replace

from .client import simple_commands
from .roles import Roles
from .terms import ok


def permissions(reopen=False):
    r = Roles("reopen" if reopen else "actions")
    base = r.resource("", "find", "update")
    part = r.resource("items", "insert")
    r.write("createRole", "editor", roles=[], privileges=[base, part])
    r.info("editor")
    r.write("grantPrivilegesToRole", "editor",
            privileges=[r.resource("items", "remove"), r.resource("other", "find")])
    r.info(showPrivileges=True)
    r.write("revokePrivilegesFromRole", "editor", privileges=[r.resource("items", "find")])
    r.info(r.ref("editor"), showPrivileges=True)
    if reopen:
        r.add("storage.flush", {"fsync": 1, "lock": False}, ok(), db="admin")
        r.info(showPrivileges=True)
        step = r.steps[-1]
        r.steps[-1] = replace(step, rules=(*step.rules, "role.recover"), reopen_before=True)
    r.write("revokePrivilegesFromRole", "editor", privileges=[r.resource("", "find"), part])
    r.info(showPrivileges=True)
    r.write("updateRole", "editor", privileges=[r.resource("items", "update")])
    r.info("editor", showPrivileges=True)
    r.write("dropRole", "editor")
    r.info()
    return r.finish()


def graph(r):
    r.write("createRole", "reader", roles=[], privileges=[r.resource("items", "find")])
    r.write("createRole", "left", roles=["reader"], privileges=[r.resource("items", "insert")])
    r.write("createRole", "right", roles=[r.ref("reader")], privileges=[r.resource("orders", "find")])
    r.write("createRole", "both", roles=["left"], privileges=[r.resource("items", "remove")])
    r.info("both", showPrivileges=True)
    r.write("grantRolesToRole", "both", roles=[r.ref("right")])
    r.info(["reader", r.ref("both")], showPrivileges=True)
    r.write("revokeRolesFromRole", "both", roles=["left"])
    r.info("both", showPrivileges=True)
    r.write("updateRole", "right", privileges=[r.resource("orders", "update")])
    r.info("both", showPrivileges=True)
    r.write("updateRole", "both", roles=["reader"])
    r.info(showBuiltinRoles=False, showPrivileges=True)
    r.write("dropAllRolesFromDatabase", 1)
    r.info()
    return r.finish()


def restrictions():
    r = Roles("restricted")
    r.write("createRole", "reports", roles=[], privileges=[],
            authenticationRestrictions=[{"clientSource": ["127.0.0.1"]}])
    r.info("reports", showAuthenticationRestrictions=False)
    r.info("reports", showAuthenticationRestrictions=True)
    r.write("updateRole", "reports", roles=[],
            authenticationRestrictions=[{"serverAddress": ["127.0.0.1"], "clientSource": ["127.0.0.0/8"]}])
    r.info("reports", showAuthenticationRestrictions=True, showPrivileges=True)
    r.write("updateRole", "reports", privileges=[r.resource("items", "find")],
            authenticationRestrictions=[{"unknown": ["127.0.0.1"]}])
    r.info("reports", showAuthenticationRestrictions=True, showPrivileges=True)
    r.write("dropRole", "reports")
    return r.finish()


def invalid():
    r = Roles("invalid")
    for args in ({"privileges": []}, {"roles": []},
                 {"roles": [], "privileges": [], "authenticationRestrictions": [{"unexpected": 1}]}):
        r.write("createRole", "localReader", **args)
        r.info()
    r.write("createRole", "localReader", roles=[], privileges=[r.resource("items", "find")])
    r.write("createRole", "localReader", roles=[], privileges=[])
    r.info(showPrivileges=True)
    r.write("dropAllRolesFromDatabase", 1)
    return r.finish()


def inventory():
    r = Roles("listing")
    r.write("createRole", "reports", roles=[], privileges=[])
    r.info()
    r.info(showBuiltinRoles=True)
    r.add("role.invalidate", {"invalidateUserCache": 1}, ok(), db="admin")
    r.info(showBuiltinRoles=True)
    r.write("dropAllRolesFromDatabase", 1)
    r.info(showBuiltinRoles=True)
    r.write("dropAllRolesFromDatabase", 1)
    return r.finish()


def fragments():
    r = Roles("fragment")
    r.write("createRole", "base", roles=[], privileges=[r.resource("items", "find")])
    r.write("createRole", "edit", roles=["base"], privileges=[r.resource("items", "update")])
    r.write("createRole", "report", roles=["base"], privileges=[r.resource("orders", "find")])
    r.fragment("edit")
    r.fragment([r.ref("edit"), "report"])
    r.write("revokeRolesFromRole", "edit", roles=["base"])
    r.fragment(r.ref("edit"))
    r.fragment(["report", "edit"])
    r.write("dropAllRolesFromDatabase", 1)
    r.info()
    return r.finish()


def histories():
    yield fragments()
    yield permissions()
    yield graph(Roles("inheritance"))
    yield restrictions()
    yield invalid()
    yield inventory()


def clients():
    yield simple_commands("role-graph", "client.roles", graph(Roles("driver")).steps)
