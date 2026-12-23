"""Unassigned private roles. No account receives a grant in this fixture."""

from dataclasses import dataclass, field

from .terms import Bag, Contains, History, Kind, Number, Step, ok

SUITE = "role-resources"
LOCAL = "catalog_resource_probe"
FIND = {"resource": {"db": LOCAL, "collection": "other"}, "actions": ["find"]}
WIDE = {"cluster": {"cluster": True}, "any": {"anyResource": True}}
BUCKETS = ("db", "collection", "all", "exact")
RESOURCES = {**WIDE, **{
    "bucket_" + k: {"db": LOCAL if k in ("db", "exact") else "",
                    "system_buckets": "readings" if k in ("collection", "exact") else ""}
    for k in BUCKETS
}}
REJECT = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})


def canonical(grant):
    resource = grant["resource"]
    if "system_buckets" in resource and resource.get("db") == "":
        return {**grant, "resource": {"system_buckets": resource["system_buckets"]}}
    return grant


@dataclass
class Probe:
    label: str
    db: str = "admin"
    steps: list = field(default_factory=list)

    @property
    def name(self):
        return "spec_read_scope_" + self.label

    def add(self, rule, command, outcome):
        self.steps.append(Step(("wire.frame", "wire.body", rule), {**command, "$db": self.db}, outcome))

    def mutate(self, command, grants, *, accepted=True):
        extra = {"roles": []} if command == "createRole" else {}
        self.add("role.resource" if accepted else "role.resource_invalid",
                 {command: self.name, "privileges": grants, **extra}, ok() if accepted else REJECT)

    def inspect(self, grants=None):
        rows = []
        if grants is not None:
            expected = Bag([canonical(grant) for grant in grants])
            rows.append(Contains({"role": self.name, "db": self.db, "isBuiltin": False, "roles": [],
                                  "inheritedRoles": [], "privileges": expected, "inheritedPrivileges": expected}))
        self.add("role.resource_info", {"rolesInfo": self.name, "showPrivileges": True}, ok(roles=rows))

    def finish(self):
        self.add("role.drop", {"dropRole": self.name}, ok())
        self.inspect()
        return History("resource_" + self.label, tuple(self.steps))


def declared(label, resource):
    p = Probe(label)
    grant = {"resource": resource, "actions": ["serverStatus" if label == "cluster" else "find"]}
    p.inspect()
    p.mutate("createRole", [grant])
    p.inspect([grant])
    p.mutate("updateRole", [FIND])
    p.inspect([FIND])
    for _ in range(2):
        p.mutate("grantPrivilegesToRole", [grant])
        p.inspect([FIND, grant])
    p.mutate("revokePrivilegesFromRole", [grant])
    p.inspect([FIND])
    p.mutate("updateRole", [grant])
    p.inspect([grant])
    return p.finish()


def invalid(label, resource, *, local=False):
    p = Probe("invalid_" + label, LOCAL + "_" + label if local else "admin")
    ordinary = {"resource": {"db": p.db, "collection": "other"}, "actions": ["find"]} if local else FIND
    bad = {"resource": resource, "actions": ["serverStatus" if label == "cluster" else "find"]}
    p.mutate("createRole", [bad], accepted=False)
    p.inspect()
    p.mutate("createRole", [ordinary])
    p.inspect([ordinary])
    for cmd in ("grantPrivilegesToRole", "updateRole"):
        p.mutate(cmd, [bad], accepted=False)
        p.inspect([ordinary])
    if not local:
        p.mutate("revokePrivilegesFromRole", [bad], accepted=False)
        p.inspect([ordinary])
    return p.finish()


def histories():
    for label, resource in RESOURCES.items():
        yield declared(label, resource)
        if resource.get("db") == "":
            yield declared(label + "_implicit", {"system_buckets": resource["system_buckets"]})
    for label, resource in WIDE.items():
        yield invalid(label, resource, local=True)
    for label, resource in (("empty", {}), ("collection_only", {"collection": "users"}),
                            ("cluster_string", {"cluster": "false"}), ("cluster_db", {"cluster": True, "db": LOCAL}),
                            ("combined", {"anyResource": True, "cluster": True}),
                            ("buckets", {"db": LOCAL, "system_buckets": "readings", "collection": "readings"})):
        yield invalid(label, resource)
