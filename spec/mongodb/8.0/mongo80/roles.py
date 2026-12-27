"""Local role graphs on private, non-admin databases with access control disabled."""

from copy import deepcopy
from dataclasses import dataclass, field

from .query import fields, simple
from .terms import Bag, Contains, History, Number, Privileges, Step, fail, ok, require

BUILTINS = ("read", "readWrite", "dbAdmin", "userAdmin", "dbOwner", "enableSharding")
ACTION_SET = {"find", "insert", "update", "remove"}


@dataclass
class Role:
    parents: set = field(default_factory=set)
    grants: set = field(default_factory=set)
    restrictions: list = field(default_factory=list)


def restrictions(values):
    require(type(values) is list, "restriction list")
    for item in values:
        require(type(item) is dict and item, "nonempty address restriction")
        if set(item) - {"clientSource", "serverAddress"}:
            return False
        for addresses in item.values():
            require(addresses in (["127.0.0.1"], ["127.0.0.0/8"]), "loopback-only profile")
    return True


class Roles:
    def __init__(self, name):
        self.database = "roles_" + simple(name)
        self.catalog = {}
        self.steps = []

    def finish(self):
        return History(self.database, tuple(self.steps))

    def add(self, rule, cmd, result, db=None, extra=()):
        body = {**deepcopy(cmd), "$db": db or self.database}
        self.steps.append(Step(("wire.frame", "wire.body", rule, *extra), body, result))

    def ref(self, role):
        return {"role": simple(role), "db": self.database}

    def resource(self, collection, *actions):
        return {"resource": {"db": self.database, "collection": collection}, "actions": list(actions)}

    def names(self, roles):
        require(type(roles) is list, "array of local role names")
        selected = []
        for item in roles:
            if type(item) is dict:
                fields(item, ["db", "role"])
                require(item["db"] == self.database, "local roles only")
                item = item["role"]
            selected.append(simple(item))
        require(len(set(selected)) == len(selected), "distinct role names")
        return selected

    def ancestors(self, roots):
        remaining, result = set(roots), set()
        while remaining:
            role = remaining.pop()
            require(role in self.catalog, "defined user role")
            result.add(role)
            remaining.update(self.catalog[role].parents - result)
        return result

    def grants(self, privileges):
        require(type(privileges) is list, "array of privilege documents")
        result = set()
        for privilege in privileges:
            fields(privilege, ["resource", "actions"])
            resource, actions = privilege["resource"], privilege["actions"]
            fields(resource, ["db", "collection"])
            require(resource["db"] == self.database, "local resources only")
            coll = resource["collection"]
            require(coll == "" or simple(coll), "database or one collection")
            require(type(actions) is list and actions and all(type(a) is str and a in ACTION_SET for a in actions),
                    "nonempty CRUD actions")
            result.update((coll, a) for a in actions)
        return result

    def effective(self, names):
        grants = set()
        for name in names:
            grants.update(self.catalog[name].grants)
        return Privileges(self.database, tuple(sorted(grants)))

    def metadata(self, name, privileges, addresses):
        if name in BUILTINS:
            require(not privileges and not addresses, "built-in identity only")
            return Contains({**self.ref(name), "isBuiltin": True},
                            ("privileges", "inheritedPrivileges", "authenticationRestrictions",
                             "inheritedAuthenticationRestrictions"))
        role = self.catalog[name]
        parents = self.ancestors(role.parents)
        info = {**self.ref(name), "isBuiltin": False,
                "roles": Bag([self.ref(k) for k in sorted(role.parents)]),
                "inheritedRoles": Bag([self.ref(k) for k in sorted(parents)])}
        absent = []
        if privileges:
            info["privileges"] = self.effective([name])
            info["inheritedPrivileges"] = self.effective(parents | {name})
        else:
            absent.extend(["privileges", "inheritedPrivileges"])
        if addresses:
            values = [self.catalog[k].restrictions for k in sorted(parents | {name})]
            info["authenticationRestrictions"] = Bag([Bag(role.restrictions)] if role.restrictions else [])
            info["inheritedAuthenticationRestrictions"] = Bag([Bag(v) for v in values if v])
        else:
            absent.extend(["authenticationRestrictions", "inheritedAuthenticationRestrictions"])
        return Contains(info, tuple(absent))

    def fragment(self, selector):
        # This release spelling describes a hypothetical user. It must
        # not create an account or grant a role to an existing subject.
        selected = self.names(selector if type(selector) is list else [selector])
        require(selected, "specific role selection")
        inherited = self.ancestors(selected)
        result = Contains({"roles": Bag([self.ref(k) for k in selected]),
                           "inheritedRoles": Bag([self.ref(k) for k in sorted(inherited)]),
                           "inheritedPrivileges": self.effective(inherited)})
        self.add("role.fragment", {"rolesInfo": selector, "showPrivileges": "asUserFragment"},
                 ok(userFragment=result))

    def info(self, selector=1, **opts):
        flags = ("showBuiltinRoles", "showPrivileges", "showAuthenticationRestrictions")
        fields(opts, [], flags)
        require(all(type(value) is bool for value in opts.values()), "boolean listing options")
        if type(selector) is int and selector == 1:
            names = sorted(self.catalog)
            if opts.get("showBuiltinRoles"):
                names.extend(BUILTINS)
        else:
            require("showBuiltinRoles" not in opts, "built-in switch is for all roles")
            names = self.names(selector if type(selector) is list else [selector])
            require(names and all(n in self.catalog or n in BUILTINS for n in names), "existing selection")
        rows = [self.metadata(n, opts.get("showPrivileges"), opts.get("showAuthenticationRestrictions"))
                for n in names]
        request = {"rolesInfo": selector, **opts, "comment": {"database": self.database}}
        extra = {"showPrivileges": "role.privileges", "showAuthenticationRestrictions": "role.addresses",
                 "showBuiltinRoles": "role.builtins"}
        step_rules = tuple(rule for flag, rule in extra.items() if opts.get(flag))
        self.add("role.info", request, ok(roles=Bag(rows)), extra=step_rules)

    def write(self, command, name, **opts):
        body = {command: name, **opts, "writeConcern": {"w": 1}, "comment": ["role", command]}
        if command == "dropAllRolesFromDatabase":
            require(type(name) is int and name == 1 and not opts, "drop local user roles")
            result = ok(n=Number(len(self.catalog), True))
            self.catalog.clear()
            return self.add("role.clear", body, result)
        simple(name)
        require(name not in BUILTINS, "user-defined roles only")
        creating = command == "createRole"
        if creating or command == "updateRole":
            fields(opts, [], ["roles", "privileges", "authenticationRestrictions"])
            if creating and not {"roles", "privileges"} <= opts.keys():
                return self.add("role.required", body, fail())
            if creating and name in self.catalog:
                return self.add("role.duplicate", body, fail())
            require(creating or name in self.catalog and ("roles" in opts or "privileges" in opts),
                    "replace a field on an existing role")
            role = Role() if creating else deepcopy(self.catalog[name])
            if "privileges" in opts:
                role.grants = self.grants(opts["privileges"])
            if "roles" in opts:
                role.parents = set(self.names(opts["roles"]))
            if "authenticationRestrictions" in opts:
                if not restrictions(opts["authenticationRestrictions"]):
                    return self.add("role.invalid_restriction", body, fail())
                role.restrictions = deepcopy(opts["authenticationRestrictions"])
            rule = "role.create" if creating else "role.replace"
        else:
            require(name in self.catalog, "existing role")
            role = deepcopy(self.catalog[name])
            if command == "dropRole":
                require(not opts and all(name not in r.parents for r in self.catalog.values()), "unreferenced role")
                del self.catalog[name]
                return self.add("role.drop", body, ok())
            if command in ("grantPrivilegesToRole", "revokePrivilegesFromRole"):
                fields(opts, ["privileges"])
                attribute = role.grants
                changes = self.grants(opts["privileges"])
                rule = "role.actions"
            else:
                require(command in ("grantRolesToRole", "revokeRolesFromRole"), "role mutation")
                fields(opts, ["roles"])
                attribute = role.parents
                changes = self.names(opts["roles"])
                rule = "role.parents"
            require(changes, "nonempty edit")
            if command.startswith("grant"):
                attribute.update(changes)
            else:
                attribute.difference_update(changes)
        require(name not in self.ancestors(role.parents), "acyclic local graph")
        self.catalog[name] = role
        self.add(rule, body, ok())
