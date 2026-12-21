"""User catalog histories on private standalone deployments."""

from .client import Call, ClientHistory
from .terms import Contains, FreshPassword
from .users import MECHANISMS, SHA256, Users


def lifecycle(name="lifecycle", reopen=False):
    u = Users(name)
    u.create("pilot", customData={"n": 1, "old": True}, digestPassword=True)
    u.info("pilot")
    u.write("updateUser", "pilot", customData={"n": 2})
    u.info(u.ref("pilot"))
    u.info("pilot", showCustomData=False, showCredentials=False)
    if reopen:
        u.reopen("pilot")
    u.write("updateUser", "pilot", pwd=FreshPassword(), digestPassword=True, mechanisms=[SHA256])
    u.info("pilot", showCustomData=True)
    u.write("dropUser", "pilot")
    u.info()
    u.create("pilot")
    u.info("pilot")
    u.write("dropAllUsersFromDatabase", 1)
    return u.finish()


def methods():
    u = Users("methods")
    u.create("trial", mechanisms=list(MECHANISMS))
    u.info("trial")
    u.write("updateUser", "trial", mechanisms=[SHA256])
    u.info("trial")
    u.write("updateUser", "trial", mechanisms=list(MECHANISMS))
    u.info("trial")
    u.write("updateUser", "trial", pwd=FreshPassword(), mechanisms=list(MECHANISMS))
    u.info("trial")
    u.write("dropUser", "trial")
    return u.finish()


def membership():
    u = Users("membership")
    r = u.roles
    r.write("createRole", "reader", roles=[], privileges=[r.resource("reports", "find")])
    r.write("createRole", "editor", roles=["reader"], privileges=[r.resource("reports", "insert")])
    r.write("createRole", "auditor", roles=[], privileges=[r.resource("notes", "find")])
    u.create("one", roles=["editor"])
    u.create("two", roles=[r.ref("reader")])
    u.info("one", showPrivileges=True)
    u.info("two")
    u.write("grantRolesToUser", "one", roles=[r.ref("auditor"), "reader"])
    u.info(["one", "two"], showPrivileges=True)
    u.write("revokeRolesFromUser", "one", roles=["reader"])
    u.info("one", showPrivileges=True)
    u.info(filter={"roles": r.ref("reader")})
    u.write("updateUser", "one", roles=["reader"])
    u.info([u.ref("one"), u.ref("two")], showPrivileges=True)
    u.info(filter={"roles": r.ref("reader")})
    u.write("dropAllUsersFromDatabase", 1)
    u.info()
    u.write("dropAllUsersFromDatabase", 1)
    r.write("dropAllRolesFromDatabase", 1)
    return u.finish()


def addresses():
    u = Users("addresses")
    u.create("one", authenticationRestrictions=[{"clientSource": ["127.0.0.1"]}])
    u.info("one")
    u.info("one", showPrivileges=True, showAuthenticationRestrictions=True)
    u.write("updateUser", "one", authenticationRestrictions=[{"serverAddress": ["127.0.0.1"]}])
    u.info("one", showPrivileges=True, showAuthenticationRestrictions=True)
    u.write("updateUser", "one", authenticationRestrictions=[{"unknown": ["127.0.0.1"]}])
    u.info("one", showPrivileges=True, showAuthenticationRestrictions=True)
    u.write("dropUser", "one")
    return u.finish()


def selection():
    a, b = Users("located"), Users("other")
    b.roles.steps = a.roles.steps
    for book in (a, b):
        book.create("shared", customData={"origin": book.database})
        book.info("shared")
    a.info(b.ref("shared"), other=b)
    a.info([a.ref("shared"), b.ref("shared")], other=b)
    a.info({"forAllDBs": True}, other=b, filter={"user": "shared"})
    a.write("dropAllUsersFromDatabase", 1)
    a.info({"forAllDBs": True}, other=b, filter={"mechanisms": SHA256})
    b.info("shared")
    b.write("dropAllUsersFromDatabase", 1)
    return a.finish()


def invalid():
    u = Users("invalid")
    u.write("createUser", "test", roles=[], mechanisms=[SHA256])
    u.info()
    u.create("test")
    u.info(showPrivileges=True)
    u.info(showAuthenticationRestrictions=True)
    u.info(showCredentials=False)
    u.write("dropUser", "test")
    return u.finish()


def histories():
    yield lifecycle()
    yield methods()
    yield membership()
    yield addresses()
    yield selection()
    yield invalid()


def clients():
    calls = []
    for step in lifecycle("driver").steps:
        cmd = dict(step.request)
        db = cmd.pop("$db")
        request = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
        sensitive = step.command in ("createUser", "updateUser")
        absent = tuple(k for k in ("readConcern", "$readPreference", "writeConcern") if k not in cmd)
        event = {"name": step.command, "database": db, "command": {} if sensitive else Contains(cmd, absent)}
        expected = Contains({"events": [event], "success": True, "reply": step.expect}, ("error",))
        rules = ("client.redact_user",) if sensitive else ("client.monitor", "client.users")
        calls.append(Call(rules, step.command, request, expected))
    yield ClientHistory("driver-user-lifecycle", tuple(calls))
