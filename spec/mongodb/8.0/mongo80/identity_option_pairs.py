"""Isolated account and role metadata on disposable, loopback-only deployments."""

from dataclasses import replace

from .operator_trials import WIRE
from .option_pairs import monitored, rejection
from .roles import Roles
from .terms import FreshPassword, History, require
from .users import SHA256, Users


SUITE = "identity-option-types"
RESTRICTIONS = ("authenticationRestrictions", "authenticationRestrictions[].clientSource",
                "authenticationRestrictions[].serverAddress")
ADDRESSES = [{"serverAddress": ["127.0.0.1"], "clientSource": ["127.0.0.1"]}]
ROLE_WRITE = ("privileges", "roles", *RESTRICTIONS)
USER_WRITE = ("customData", "roles", "digestPassword", "mechanisms", *RESTRICTIONS)
ROLES = {
    "createRole": ROLE_WRITE, "updateRole": ROLE_WRITE, "dropRole": (), "dropAllRolesFromDatabase": (),
    "grantPrivilegesToRole": ("privileges",), "revokePrivilegesFromRole": ("privileges",),
    "grantRolesToRole": ("roles",), "revokeRolesFromRole": ("roles",),
    "rolesInfo": ("showBuiltinRoles", "showPrivileges", "showAuthenticationRestrictions"),
}
USERS = {
    "createUser": USER_WRITE, "updateUser": USER_WRITE, "dropUser": (), "dropAllUsersFromDatabase": (),
    "grantRolesToUser": ("roles",), "revokeRolesFromUser": ("roles",),
    "usersInfo": ("showCustomData", "showPrivileges", "showAuthenticationRestrictions", "filter"),
}


def options():
    for command, paths in {**ROLES, **USERS}.items():
        if not command.endswith("Info"):
            yield command, "writeConcern"
        for path in paths:
            yield command, path


def contrast(steps, command, path):
    # The penultimate step describes pre-state and precedes the successful
    # control. Insert the rejection just ahead of that observation.
    control = steps[-1]
    require(command == control.command, "one typed control")
    rule = "option.role_type" if command in ROLES else "option.user_type"
    bad = rejection(WIRE, control.request, path, rule)
    unexpected = ("roles", "userFragment") if command in ROLES else ("users",)
    steps.insert(-2, replace(bad, expect=replace(bad.expect, absent=bad.expect.absent + unexpected)))


def role_case(space, command, path):
    m = Roles(space)
    m.write("createRole", "base", roles=[], privileges=[m.resource("other", "insert")])
    grant = m.resource("items", "find")
    if command != "createRole":
        m.write("createRole", "child", roles=["base"] if command == "revokeRolesFromRole" else [],
                privileges=[grant] if command in ("revokePrivilegesFromRole", "rolesInfo") else [],
                authenticationRestrictions=ADDRESSES if command == "rolesInfo" else [])

    def observe():
        m.info(showPrivileges=True, showAuthenticationRestrictions=True)

    observe()
    if command in ("createRole", "updateRole"):
        m.write(command, "child", roles=["base"], privileges=[grant], authenticationRestrictions=ADDRESSES)
    elif command == "rolesInfo":
        m.info(**{path: True})
    elif command in ("grantPrivilegesToRole", "revokePrivilegesFromRole"):
        m.write(command, "child", privileges=[grant])
    elif command in ("grantRolesToRole", "revokeRolesFromRole"):
        m.write(command, "child", roles=["base"])
    else:
        m.write(command, 1 if command == "dropAllRolesFromDatabase" else "child")
    contrast(m.steps, command, path)
    observe()
    return m.steps


def user_case(space, command, path):
    m = Users(space)
    m.roles.write("createRole", "base", roles=[], privileges=[m.roles.resource("items", "find")])
    if command != "createUser":
        m.create("subject", roles=["base"] if command in ("revokeRolesFromUser", "usersInfo") else [],
                 customData={"revision": 1}, authenticationRestrictions=[{"clientSource": ["127.0.0.0/8"]}])
        # Establish the account UUID before any rejected request.
        m.info("subject")
    if path == "filter":
        m.create("other")

    def observe():
        if "subject" in m.catalog:
            m.info("subject", showPrivileges=True, showAuthenticationRestrictions=True, showCredentials=False)
        else:
            m.info(showCredentials=False)

    observe()
    if command in ("createUser", "updateUser"):
        m.write(command, "subject", roles=["base"], customData={"revision": 2}, pwd=FreshPassword(),
                digestPassword=True, mechanisms=[SHA256], authenticationRestrictions=ADDRESSES)
    elif command == "usersInfo":
        if path == "filter":
            m.info(filter={"user": "subject"})
        elif path == "showAuthenticationRestrictions":
            m.info("subject", showPrivileges=True, showAuthenticationRestrictions=True)
        else:
            m.info("subject", **{path: path != "showCustomData"})
    elif command in ("grantRolesToUser", "revokeRolesFromUser"):
        m.write(command, "subject", roles=["base"])
    else:
        m.write(command, 1 if command == "dropAllUsersFromDatabase" else "subject")
    contrast(m.roles.steps, command, path)
    observe()
    return m.roles.steps


def independent(plan, index):
    # The final four positions are a rejection, an unchanged-state check,
    # a control, and a final check. All earlier bindings must have passed.
    return index > len(plan.steps) - 4


def histories(*, driver):
    for i, (command, path) in enumerate(options()):
        space = ("pair_c_" if driver else "pair_w_") + str(i)
        label = "identity_type_" + command + "_" + path.replace("[].", "_")
        steps = role_case(space, command, path) if command in ROLES else user_case(space, command, path)
        plan = History(label, tuple(steps))
        yield monitored(plan, "client.identity_pair") if driver else plan
