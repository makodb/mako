"""Unassigned role privilege declarations on the private admin database."""

from dataclasses import replace

from . import role_resources as roles
from .operator_trials import WIRE, failure
from .option_pairs import malformed, monitored
from .terms import History, Step, require


PREFIX = "typed_privilege_"
SUITE = "declaration-privileges"
COMMANDS = ("createRole", "updateRole", "grantPrivilegesToRole", "revokePrivilegesFromRole")
BASE = {"db": roles.LOCAL, "collection": "items"}
FIELDS = {
    "actions": BASE, "resource": BASE,
    "resource.db": BASE, "resource.collection": BASE,
    "resource.system_buckets": roles.RESOURCES["bucket_exact"],
    "resource.anyResource": roles.RESOURCES["any"], "resource.cluster": roles.RESOURCES["cluster"],
}


def conflicts():
    bools = ("cluster", "anyResource")
    for flag in bools:
        for other in (*bools, "db", "collection", "system_buckets"):
            if flag != other:
                yield {flag: True, other: True if other in bools else "foo"}
    yield {"db": roles.LOCAL, "collection": "items", "system_buckets": "readings"}
    yield {"db": roles.LOCAL}
    yield {"collection": "items"}


def invalid(body, path):
    grant, = body["privileges"]
    yield malformed(body, "privileges[]." + path), None, "declaration.privilege_type"
    if path in ("actions", "resource"):
        missing = {key: value for key, value in grant.items() if key != path}
        yield {**body, "privileges": [missing]}, 40414, "declaration.privilege_required"
    if path == "actions":
        changed = {**grant, "actions": ["find", 1]}
        yield {**body, "privileges": [changed]}, None, "declaration.privilege_type"
    if path == "resource":
        for resource in conflicts():
            yield {**body, "privileges": [{**grant, "resource": resource}]}, 2, "declaration.privilege_conflict"


def history(command, path, *, driver):
    require(command in COMMANDS and path in FIELDS, "privilege command and field")
    label = command + "_" + path.replace(".", "_")
    p = roles.Probe("typed_" + ("c_" if driver else "w_") + label)
    action = "serverStatus" if path == "resource.cluster" else "find"
    grant = {"resource": FIELDS[path], "actions": [action]}
    p.inspect()
    before = None
    if command != "createRole":
        before = [roles.FIND]
        if command == "revokePrivilegesFromRole":
            before.append(grant)
        p.mutate("createRole", before)
        p.inspect(before)
    previous = p.steps[-1]
    p.mutate(command, [grant])
    control = p.steps.pop()
    for request, code, rule in invalid(control.request, path):
        reply = failure(code)
        reply = replace(reply, absent=(*reply.absent, "roles", "userFragment"))
        p.steps.extend((Step((*WIRE, rule), request, reply), previous))
    p.steps.append(control)
    if command == "revokePrivilegesFromRole":
        final = [roles.FIND]
    elif command == "grantPrivilegesToRole":
        final = [roles.FIND, grant]
    else:
        final = [grant]
    p.inspect(final)
    return History(PREFIX + label, p.finish().steps)


def histories(*, driver):
    for command in COMMANDS:
        for path in FIELDS:
            plan = history(command, path, driver=driver)
            yield monitored(plan, "client.declared_privileges") if driver else plan
