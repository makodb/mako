"""Metadata for disposable users. The model never receives a password or verifier."""

from copy import deepcopy
from dataclasses import dataclass, field, replace

from .fields import user_form
from .predicate import predicate
from .query import fields, simple
from .roles import Roles, restrictions
from .terms import Bag, Bind, Contains, FreshPassword, History, IfPresent, Kind, Number, Ref, fail, ok, require

SHA256 = "SCRAM-SHA-256"
MECHANISMS = ("SCRAM-SHA-1", SHA256)


@dataclass
class User:
    label: str
    methods: tuple
    roles: set = field(default_factory=set)
    custom: dict | None = None
    addresses: list = field(default_factory=list)
    observed: bool = False


class Users:
    def __init__(self, name):
        self.name = "users_" + simple(name)
        self.roles = Roles(self.name)
        self.database = self.roles.database
        self.catalog = {}
        self.sequence = 0

    def finish(self):
        return History(self.name, tuple(self.roles.steps))

    def ref(self, name):
        return {"db": self.database, "user": simple(name)}

    def write(self, command, name, **opts):
        body = {command: name, **opts, "comment": ["user", command], "writeConcern": {"w": 1}}
        if command == "dropAllUsersFromDatabase":
            require(type(name) is int and name == 1 and not opts, "local users only")
            count = len(self.catalog)
            self.catalog.clear()
            return self.roles.add("user.clear", body, ok(n=Number(count, True)))
        simple(name)
        creating = command == "createUser"
        require(creating or name in self.catalog, "existing user")
        if command == "dropUser":
            require(not opts, "no extra removal fields")
            del self.catalog[name]
            return self.roles.add("user.drop", body, ok())
        if command in ("grantRolesToUser", "revokeRolesFromUser"):
            fields(opts, ["roles"])
            selected = self.roles.names(opts["roles"])
            require(selected and set(selected) <= self.roles.catalog.keys(), "local user-defined roles")
            if command == "grantRolesToUser":
                self.catalog[name].roles.update(selected)
            else:
                self.catalog[name].roles.difference_update(selected)
            return self.roles.add("user.roles", body, ok())
        require(creating or command == "updateUser", "user mutation")
        fields(opts, [], ["roles", "customData", "mechanisms", "authenticationRestrictions",
                          "pwd", "digestPassword"])
        if creating:
            require(name not in self.catalog and {"roles", "mechanisms"} <= opts.keys(),
                    "new user with explicit roles and mechanisms")
            if "pwd" not in opts:
                return self.roles.add("user.password", body, fail())
            user = User(self.name + "_id" + str(self.sequence), ())
        else:
            require(opts, "update at least one field")
            user = deepcopy(self.catalog[name])
        if "pwd" in opts:
            require(type(opts["pwd"]) is FreshPassword and "mechanisms" in opts,
                    "disposable password and explicit methods")
        if "digestPassword" in opts:
            require("pwd" in opts and opts["digestPassword"] is True, "server-side password processing")
        if "mechanisms" in opts:
            methods = opts["mechanisms"]
            require(type(methods) is list and methods and all(m in MECHANISMS for m in methods)
                    and len(set(methods)) == len(methods), "documented mechanisms")
            if "pwd" not in opts and not set(methods) <= set(user.methods):
                return self.roles.add("user.subset", body, fail())
            user.methods = tuple(methods)
        if "roles" in opts:
            names = set(self.roles.names(opts["roles"]))
            require(names <= self.roles.catalog.keys(), "defined local roles")
            user.roles = names
        if "customData" in opts:
            require(type(opts["customData"]) is dict and opts["customData"], "nonempty metadata")
            user.custom = deepcopy(opts["customData"])
        if "authenticationRestrictions" in opts:
            if not restrictions(opts["authenticationRestrictions"]):
                return self.roles.add("user.invalid_address", body, fail())
            user.addresses = deepcopy(opts["authenticationRestrictions"])
        if creating:
            self.sequence += 1
        self.catalog[name] = user
        self.roles.add("user.create" if creating else "user.update", body, ok())

    def create(self, name, **opts):
        self.write("createUser", name, pwd=FreshPassword(), **{"roles": [], "mechanisms": [SHA256], **opts})

    def document(self, name):
        user = self.catalog[name]
        doc = {**self.ref(name), "_id": self.database + "." + name,
               "roles": [self.roles.ref(k) for k in sorted(user.roles)], "mechanisms": list(user.methods)}
        if user.custom:
            doc["customData"] = deepcopy(user.custom)
        return doc

    def result(self, name, options, single):
        doc = self.document(name)
        user = self.catalog[name]
        if user.observed:
            doc["userId"] = Ref(user.label)
        elif single:
            doc["userId"] = Bind(user.label, Kind.UUID, fresh=True)
        else:
            doc["userId"] = Kind.UUID
        doc["roles"] = Bag(doc["roles"])
        doc["mechanisms"] = Bag(doc["mechanisms"])
        absent = ["credentials", "pwd"]
        if not options.get("showCustomData", True):
            doc.pop("customData", None)
            absent.append("customData")
        if options.get("showPrivileges"):
            group = self.roles.ancestors(user.roles)
            doc["inheritedRoles"] = Bag([self.roles.ref(k) for k in sorted(group)])
            doc["inheritedPrivileges"] = self.roles.effective(group)
        else:
            absent.extend(["inheritedRoles", "inheritedPrivileges"])
        if options.get("showAuthenticationRestrictions"):
            require(options.get("showPrivileges") and user.addresses, "show explicit addresses with privileges")
            require(not any(self.roles.catalog[k].restrictions for k in group), "unrestricted role parents")
            doc["authenticationRestrictions"] = Bag(user.addresses)
            doc["inheritedAuthenticationRestrictions"] = IfPresent([])
        else:
            absent.append("authenticationRestrictions")
            if not options.get("showPrivileges"):
                absent.append("inheritedAuthenticationRestrictions")
        if single:
            user.observed = True
        return Contains(doc, tuple(absent))

    def info(self, selector=1, *, other=None, **opts):
        flags = {"showCustomData", "showPrivileges", "showAuthenticationRestrictions", "showCredentials"}
        fields(opts, [], flags | {"filter"})
        require(all(type(opts[k]) is bool for k in flags & opts.keys()) and not opts.get("showCredentials"),
                "boolean switches and no credential requests")
        kind = user_form(selector)
        require(kind, "documented user selector")
        body = {"usersInfo": selector, **opts, "comment": {"selection": kind}}
        all_users = kind in ("database", "all_databases")
        if all_users and (opts.get("showPrivileges") or opts.get("showAuthenticationRestrictions")):
            return self.roles.add("user.bulk_flags", body, fail())
        owners = [self] if other is None else [self, other]
        people = {(d.database, name): d for d in owners for name in d.catalog}
        if all_users:
            require(kind == "all_databases" or other is None, "local database")
            selected = list(people)
        else:
            targets = selector if kind == "list" else [selector]
            selected = [(x["db"], x["user"]) if type(x) is dict else (self.database, x) for x in targets]
            require(len(set(selected)) == len(selected) and all(k in people for k in selected),
                    "distinct known accounts")
        extra = []
        if "filter" in opts:
            query = opts["filter"]
            require(all_users and type(query) is dict and query and set(query) <= {"roles", "user", "db", "mechanisms"},
                    "public fields on all-user listings")
            match = predicate(query, set())
            selected = [(db, n) for db, n in selected if match(people[db, n].document(n))]
            extra.append("user.filter")
        if opts.get("showPrivileges"):
            extra.append("user.privileges")
        if opts.get("showAuthenticationRestrictions"):
            extra.append("user.addresses")
        single = kind in ("username", "qualified")
        rows = [people[db, name].result(name, opts, single) for db, name in selected]
        self.roles.add("user.info", body, ok(users=rows if single else Bag(rows)), extra=extra)

    def reopen(self, name):
        user = self.catalog[name]
        require(user.observed and len(self.catalog) == 1, "one observed account identity")
        self.roles.add("storage.flush", {"fsync": 1, "lock": False}, ok(), db="admin")
        self.info(name)
        step = self.roles.steps[-1]
        self.roles.steps[-1] = replace(step, rules=(*step.rules, "user.recover"),
                                      reopen_before=True, preserve=(user.label,))
