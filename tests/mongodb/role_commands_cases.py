"""MongoDB standalone role and privilege management, including ordered errors."""
from bson import BSON, Decimal128, Int64
from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB, OTHER = "role_tests", "role_other"
REMOVE = {"dropAllRolesFromDatabase": 1}
INFO = {"rolesInfo": "editor"}
RESOURCE = {"db": DB, "collection": "items"}
PRIVILEGE = {"resource": RESOURCE, "actions": ["find", "update"]}
READ = {"role": "read", "db": DB}
EMPTY = {"roles": [], "privileges": []}
CREATE = {"createRole": "editor", **EMPTY}
NAMES = {
    "createRole": ("readerCase", EMPTY), "updateRole": ("missing", {"roles": []}),
    "dropRole": ("missing", {}), "dropAllRolesFromDatabase": (1, {}),
    "grantRolesToRole": ("missing", {"roles": ["read"]}),
    "revokeRolesFromRole": ("missing", {"roles": ["read"]}),
    "grantPrivilegesToRole": ("missing", {"privileges": [PRIVILEGE]}),
    "revokePrivilegesFromRole": ("missing", {"privileges": [PRIVILEGE]}),
    "rolesInfo": ("missing", {}), "invalidateUserCache": (1, {}),
}


def admission():
    for label, _, cmd in envelopes(NAMES, NAMES):
        # All modifying cases use the suite's two private databases.
        database = OTHER if cmd["$db"] == "admin" else DB
        setup = [{**REMOVE, "$db": database}] if "createRole" in cmd else []
        yield label, setup, {**cmd, "$db": database}
    for name, (_, fields) in NAMES.items():
        for i, target in enumerate([None, True, 1, 0, 2, {}, [], [READ], "", "read", "a.b", "a\0b"]):
            for j, options in enumerate([{}, {"help": True}, {"unknown": True}, {"maxTimeMS": -2}]):
                setup = [REMOVE] if name == "createRole" else []
                yield f"name-{name}-{i}-{j}", setup, {name: target, **fields, **options}
        for j, options in enumerate([{}, {"help": True}, {"unknown": True}, {"readConcern": {"level": "majority"}}]):
            yield f"bare-{name}-{j}", [], {name: 1, **options}
    yield "clear", [REMOVE, {**REMOVE, "$db": OTHER}], {"rolesInfo": 1}
    for database in ["local", "$external"]:
        yield f"special-{database}", [], {**CREATE, "$db": database}


def options():
    values = [None, True, False, {}, [], 1, 0, 2, -1, 1.0, Int64(1), Decimal128("1"), "yes", "asUserFragment"]
    for i, val in enumerate([*values, "read", "editor", "missing", [READ], [1], [None], [False],
                              {"role": "read"}, {"db": DB}, {"forAllDBs": True}, {**READ, "x": 1}]):
        for j, extra in enumerate([{}, {"showPrivileges": True}, {"showPrivileges": "asUserFragment"},
                                    {"showAuthenticationRestrictions": True}, {"help": True}]):
            yield f"info-{i}-{j}", [], {"rolesInfo": val, **extra}
    for key in ["showPrivileges", "showBuiltinRoles", "showAuthenticationRestrictions", "filter"]:
        for i, val in enumerate(values):
            for j, extra in enumerate([{}, {"help": True}]):
                yield f"flag-{key}-{i}-{j}", [], {"rolesInfo": "read", key: val, **extra}
    for db in [DB, "admin"]:
        names = ["read", "readWrite", "dbAdmin", "userAdmin", "dbOwner", "enableSharding", "root", "__system"]
        if db == "admin":
            names.extend(["backup", "clusterAdmin", "clusterManager", "clusterMonitor", "dbAdminAnyDatabase",
                          "directShardOperations", "hostManager", "readAnyDatabase", "readWriteAnyDatabase",
                          "restore", "searchCoordinator", "userAdminAnyDatabase", "__queryableBackup"])
        for role in names:
            yield f"builtin-{db}-{role}", [], {"rolesInfo": role, "$db": db, "showPrivileges": True,
                                               "showAuthenticationRestrictions": True}
        yield f"builtin-{db}-foreign", [], {"rolesInfo": ["read", READ, {"role": "root", "db": "admin"}], "$db": db}


def syntax():
    privilege_cases = [
        None, True, 1, {}, [], "read", [None], [False], ["find"], [{}], [{"resource": RESOURCE}],
        [{"actions": ["find"]}], [{**PRIVILEGE, "extra": 1}], [PRIVILEGE, PRIVILEGE],
    ]
    for resource in [
        None, True, [], "s", {}, {**RESOURCE, "x": 1}, {"db": DB}, {"db": 1, "collection": ""},
        {"collection": "x"}, {"db": DB, "collection": 1}, {"db": OTHER, "collection": "c"},
        {"db": DB, "collection": "$foo"}, {"db": DB, "collection": "x\0y"}, {"cluster": False},
        {"cluster": ""}, {"anyResource": 0}, {"cluster": True, "anyResource": True},
        {"cluster": True, "db": DB}, {"db": DB, "system_buckets": "x"}, {"system_buckets": "x"},
        {"db": "", "collection": "x"}, {"collection": "items", "db": DB, "system_buckets": "data"},
    ]:
        privilege_cases.append([{"resource": resource, "actions": ["find"]}])
    for actions in [None, True, {}, "find", [], [None], [3], ["foo"], ["find", "foo"], ["bad", "other"],
                    ["anyAction"], ["internal"], ["update", "find", "update"]]:
        privilege_cases.append([{"resource": RESOURCE, "actions": actions}])
    for key, values in [
        ("privileges", privilege_cases),
        ("roles", [None, "x", 1, [], [None], [1], [False], [[]], [""], ["a\0b"], [{}], [{"role": "r"}],
                   [{"db": "d"}], [{"role": "read", "db": 1}], [{"role": 3, "db": "d"}], [{**READ, "x": 1}],
                   [{"role": "read", "db": ""}], [{"role": "read", "db": OTHER}], ["editor"], [READ, READ]]),
        ("authenticationRestrictions", [None, True, "x", {}, [1], [{}], [{"x": 1}], [{"clientSource": 1}],
                   [{"clientSource": []}], [{"clientSource": [True]}], [{"clientSource": ["x"]}],
                   [{"clientSource": ["127.0.0.123/8", "::1"]}], [{"serverAddress": ["10.0.0.0/8"]}]])
    ]:
        for i, v in enumerate(values):
            for j, extra in enumerate([{}, {"help": True}, {"unknown": 1}, STRICT]):
                yield f"syntax-{key}-{i}-{j}", [REMOVE], {**CREATE, key: v, **extra}
    yield "end-syntax", [REMOVE], INFO


def changes():
    full = {**INFO, "showPrivileges": True, "showAuthenticationRestrictions": True}
    def role(value):
        return {"role": value, "db": DB}
    grants = [
        CREATE, CREATE, INFO, {"updateRole": "editor"}, {"updateRole": "editor", "roles": ["read"]},
        {"updateRole": "editor", "authenticationRestrictions": [{"clientSource": ["127.0.0.1"],
                                                                 "serverAddress": ["127.0.0.0/8"]}]},
        {"updateRole": "editor", "privileges": [PRIVILEGE]}, {"grantPrivilegesToRole": "editor",
         "privileges": [{**PRIVILEGE, "actions": ["insert", "update"]}]},
        {"revokePrivilegesFromRole": "editor", "privileges": [{**PRIVILEGE, "actions": ["find"]}]},
        {"updateRole": "editor", "authenticationRestrictions": []},
        {"revokeRolesFromRole": "editor", "roles": ["read"]},
        {"grantRolesToRole": "editor", "roles": ["missing"]},
        {"grantRolesToRole": "editor", "roles": ["editor"]},
        {"grantRolesToRole": "editor", "roles": [{"role": "read", "db": OTHER}]},
        {**CREATE, "createRole": "parent", "roles": [role("editor")]},
        {"updateRole": "editor", "roles": ["parent"]},
        {"grantRolesToRole": "editor", "roles": ["parent"]},
        {"grantRolesToRole": "editor", "roles": ["read", READ]},
        {"revokeRolesFromRole": "editor", "roles": ["read", "never"]},
        {"rolesInfo": "parent", "showPrivileges": True}, {"rolesInfo": 1, "showPrivileges": True},
        {"dropRole": "editor"}, {"rolesInfo": "parent"}, {"dropRole": "editor"}, REMOVE, REMOVE,
    ]
    for i, cmd in enumerate(grants):
        yield f"change-{i}", [], cmd
        yield f"verify-{i}", [], full
    for name, (_, fields) in NAMES.items():
        if name.startswith(("grant", "revoke")):
            for i, key in enumerate(["read", "unset", "editor"]):
                yield f"empty-{name}-{i}", [REMOVE, CREATE], {name: key, next(iter(fields)): []}
    yield "end", [], REMOVE


def inheritance():
    custom = {**CREATE, "roles": ["read"], "privileges": [{"resource": {"db": DB, "collection": ""},
                                                            "actions": ["insert"]}],
              "authenticationRestrictions": [{"clientSource": ["192.0.2.0/24"]}]}
    yield "overlap", [custom], {**INFO, "showPrivileges": True}
    yield "list-restricted", [], {"rolesInfo": 1, "showAuthenticationRestrictions": True}
    yield "list-details", [], {"rolesInfo": 1, "showPrivileges": True, "showAuthenticationRestrictions": True}
    yield "clear-parent", [], {"updateRole": "editor", "roles": []}
    yield "fragment-restrictions", [], {**INFO, "showPrivileges": "asUserFragment",
                                         "showAuthenticationRestrictions": True}
    parent = {**CREATE, "createRole": "parent", "roles": ["editor"]}
    yield "child", [parent], {"rolesInfo": "parent", "showPrivileges": True, "showAuthenticationRestrictions": True}
    yield "overlap-end", [], REMOVE
    for name in ["updateRole", "grantRolesToRole", "revokeRolesFromRole"]:
        for target in ["read", "missing"]:
            yield f"missing-{name}-{target}", [], {name: target, "roles": ["absent"]}
    all_actions = {**PRIVILEGE, "actions": ["anyAction"]}
    for i, action in enumerate(["find", "update"]):
        changed = {**PRIVILEGE, "actions": [action]}
        setup = [REMOVE, {**CREATE, "privileges": [all_actions]},
                 {"revokePrivilegesFromRole": "editor", "privileges": [changed]}]
        yield f"all-except-{i}", setup, {**INFO, "showPrivileges": True}
        yield f"restored-{i}", [{"grantPrivilegesToRole": "editor", "privileges": [changed]}], {**INFO, "showPrivileges": True}
    yield "clear-restored", [], REMOVE


def wire():
    for name, (_, fields) in NAMES.items():
        for i, extra in enumerate([[(name, 1)], [("comment", 1), ("comment", 2)],
                                   [("help", False), ("help", True)], [("roles", []), ("roles", [])],
                                   [("privileges", []), ("privileges", [])],
                                   [("writeConcern", {}), ("writeConcern", {"w": 1})],
                                   [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))]]):
            body = rawdoc([(name, "missing"), *fields.items(), *extra, ("$db", DB)]).raw
            yield f"raw-{name}-{i}", frame(body, i % 2)
        for i, opts in enumerate([{}, STRICT, {"help": True}, {"maxTimeMS": -1}]):
            body = BSON.encode({name: "missing", **fields, **opts, "$db": DB})
            yield f"sequence-{name}-{i}", frame(body, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        for db in [DB, OTHER]:
            conn[db].command(REMOVE)
        try:
            rows = []
            for series in [admission, options, syntax, changes, inheritance]:
                rows.extend(capture_commands(address, client, DB, series()))
            rows.extend(capture_wire(address, wire()))
            return rows
        finally:
            for db in [DB, OTHER]:
                conn[db].command(REMOVE)


def role_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
