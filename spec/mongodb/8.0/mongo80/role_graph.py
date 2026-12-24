"""No-op and rejected updates to a local three-role inheritance chain."""

from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .roles import Roles
from .terms import History, Step, ok


PREFIX = "role_graph_"
SUITE = "role-graph"


def chain(space):
    r = Roles(space)
    for name, parents in (("first", []), ("second", ["first"]), ("third", ["second"])):
        r.write("createRole", name, roles=parents, privileges=[r.resource(name, "find")])
    r.info(showPrivileges=True)
    return r


def cases(r, kind):
    if kind == "cycle":
        yield {"createRole": "self", "roles": [r.ref("self")], "privileges": []}, "role.self_create", False
        for command in ("grantRolesToRole", "updateRole"):
            for parent in ("first", "second", "third"):
                yield {command: "first", "roles": [r.ref(parent)]}, "role.cycle", False
    if kind == "absent":
        for command in ("grantRolesToRole", "updateRole"):
            yield {command: "absent", "roles": [r.ref("first")]}, "role.undefined", False
            yield {command: "first", "roles": [r.ref("absent")]}, "role.undefined", False
        yield {"grantRolesToRole": "second", "roles": [r.ref("first")]}, "role.noop", True
        for name in ("absent", "third"):
            yield {"revokeRolesFromRole": "second", "roles": [r.ref(name)]}, "role.noop", True
        both = ["absent", r.ref("third")]
        yield {"revokeRolesFromRole": "second", "roles": both}, "role.noop", True
        action = r.resource("unused", "insert")
        yield {"revokePrivilegesFromRole": "third", "privileges": [action]}, "role.ungranted", True
    if kind == "empty":
        for key, names in (("roles", ("grantRolesToRole", "revokeRolesFromRole")),
                           ("privileges", ("grantPrivilegesToRole", "revokePrivilegesFromRole"))):
            for command in names:
                yield {command: "second", key: []}, "role.empty_edit", False


def history(kind, *, driver):
    r = chain(("graph_c_" if driver else "graph_w_") + kind)
    before = r.steps[-1]
    for cmd, rule, success in cases(r, kind):
        req = {**cmd, "$db": r.database}
        r.steps.append(Step((*WIRE, rule), req, ok() if success else failure(None)))
        r.steps.append(before)
    r.write("revokeRolesFromRole", "second", roles=["first"])
    r.info(showPrivileges=True)
    r.write("grantRolesToRole", "second", roles=[r.ref("first")])
    r.info(showPrivileges=True)
    return History(PREFIX + kind, tuple(r.steps))


def independent(plan, index):
    return index > 4


def histories(*, driver):
    for kind in ("cycle", "absent", "empty"):
        plan = history(kind, driver=driver)
        yield monitored(plan, "client.role_graph") if driver else plan
