"""Command error boundaries, with independently derived postconditions."""

from dataclasses import replace

from . import capped, internal_info, replica, routing, secure, stable
from .histories import read_all
from .roles import Roles
from .terms import Contains, History, Kind, Number, OneOf, Step, fail, ok, require
from .users import Users

SUITE = "command-admission"
WIRE = ("wire.frame", "wire.body")
ABSENT = ("writeConcernError", "writeErrors")
REJECT = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY}, ABSENT)


def exact(code, name):
    return Contains({**fail(code).fields, "codeName": name}, ABSENT)


def strict(request):
    """Issue an otherwise unversioned command outside v1 with both options."""
    require("$db" in request and not set(stable.API_KEYS).intersection(request), "unversioned request")
    fields = {k: v for k, v in request.items() if k != "$db"}
    return Step((*WIRE, "api.strict"), {**fields, **stable.STRICT, "$db": request["$db"]},
                replace(stable.error("api.strict"), absent=ABSENT))


def roles():
    r = Roles("edge")
    r.write("createRole", "reader", roles=[], privileges=[r.resource("items", "find")])
    r.write("createRole", "editor", roles=["reader"], privileges=[r.resource("items", "insert")])
    r.write("createRole", "lead", roles=["editor"], privileges=[r.resource("items", "update")])
    r.info(showPrivileges=True)
    r.add("role.missing", {"dropRole": "unknown"}, exact(31, "RoleNotFound"))
    r.info(showPrivileges=True)
    for command, target, parents in (
        ("grantRolesToRole", "reader", ["unknown"]),
        ("grantRolesToRole", "unknown", ["reader"]),
        ("grantRolesToRole", "reader", []),
        ("grantRolesToRole", "read", ["reader"]),
        ("revokeRolesFromRole", "editor", []),
        ("revokeRolesFromRole", "readWrite", ["read"]),
    ):
        r.add("role.invalid_edge", {command: target, "roles": parents}, REJECT)
        r.info(showPrivileges=True)
    for parent in ("reader", "editor", "lead"):
        for command in ("grantRolesToRole", "updateRole"):
            r.add("role.cycle", {command: "reader", "roles": [parent]}, REJECT)
            r.info(showPrivileges=True)
    # All three edits preserve exactly the original direct and transitive grants.
    for command, parent in (("grantRolesToRole", "reader"), ("revokeRolesFromRole", "lead"),
                            ("revokeRolesFromRole", "unknown")):
        r.add("role.noop", {command: "editor", "roles": [parent]}, ok())
        r.info(showPrivileges=True)
    r.steps.append(strict({"dropAllRolesFromDatabase": 1, "$db": r.database}))
    r.info(showPrivileges=True)
    r.write("dropAllRolesFromDatabase", 1)
    r.info()
    return r.finish()


def users():
    u = Users("edge")
    r = u.roles
    r.write("createRole", "reader", roles=[], privileges=[r.resource("items", "find")])
    r.write("createRole", "editor", roles=["reader"], privileges=[r.resource("items", "insert")])
    u.create("owner", roles=["editor"], customData={"department": "reports"})
    u.info("owner", showPrivileges=True)
    r.add("user.missing", {"dropUser": "unknown"}, exact(11, "UserNotFound"))
    u.info("owner", showPrivileges=True)
    for command in ("grantRolesToUser", "revokeRolesFromUser"):
        for values in ([], [{}], [1], [{"role": "reader"}], [{"role": "", "db": u.database}]):
            r.add("user.invalid_edge", {command: "owner", "roles": values}, REJECT)
            u.info("owner", showPrivileges=True)
    # The inherited role is absent from the direct set. Revoking it
    # cannot remove the privileges granted through editor.
    r.add("user.noop", {"revokeRolesFromUser": "owner", "roles": ["reader"]}, ok())
    u.info("owner", showPrivileges=True)
    r.steps.append(strict({"dropAllUsersFromDatabase": 1, "$db": u.database}))
    u.info("owner", showPrivileges=True)
    u.write("dropAllUsersFromDatabase", 1)
    u.info()
    r.write("dropAllRolesFromDatabase", 1)
    r.info()
    return u.finish()


def invalid_name():
    c = capped.Collection("invalid_namespace")
    c.insert(1)
    c.stats()
    errors = OneOf((exact(73, "InvalidNamespace"), exact(26, "NamespaceNotFound")))
    for name in ("", "\0", "a\0b"):
        c.emit({"convertToCapped": name, "size": 1024}, errors, "capped.namespace")
        c.stats()
        read_all(c.m)
    c.copy()
    c.stats()
    read_all(c.m)
    return c.m.finish()


def anonymous():
    hello, = secure.handshake().steps
    steps = [hello]
    for command in ("dropAllRolesFromDatabase", "dropAllUsersFromDatabase", "dropDatabase"):
        steps.extend((Step((*WIRE, "access.remove"), {command: 1, "$db": "private_denied"},
                           exact(13, "Unauthorized")), hello))
    return History("anonymous_removals", tuple(steps), "secure")


def router_options(command):
    """Outside v1 and write concern support. Separate the two invalid options."""
    from .concern_options import unsupported
    body = {**command, "$db": "admin"}
    return (strict(body), unsupported(body, {"w": 1}, "wc.unsupported"))


def campaigns():
    from . import collection_move, redistribution
    return (redistribution.overlap("abort", admission=True),
            redistribution.overlap("commit", admission=True),
            redistribution.stop_unshard(admission=True), collection_move.move(cancel=True, admission=True))


def histories():
    yield roles()
    yield users()
    yield invalid_name()
    yield anonymous()
    identify = internal_info.identify()
    yield History("strict_endpoint", (strict(identify.request), identify))
    catalog = routing.listing()
    command = {"transitionFromDedicatedConfigServer": 1, "$db": "admin"}
    yield History("strict_config_transition", (catalog, strict(command), catalog), replica.ROUTER)
    yield from campaigns()
