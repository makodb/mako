"""User administration on disposable servers. Never record salted verifiers."""
import base64

from bson import BSON, Binary, Decimal128, Int64
from pymongo.errors import OperationFailure
from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB, OTHER = "user_tests", "user_other"
USER = "observer"
EXAMPLE = "example-only"
RESET = {"dropAllUsersFromDatabase": 1}
ROLES = {"roles": ["read"]}
CREATE = {"createUser": USER, "pwd": EXAMPLE, **ROLES}
ONE, TWO = "SCRAM-SHA-1", "SCRAM-SHA-256"
NAMES = {
    "createUser": ("noPassword", ROLES), "updateUser": ("missing", ROLES),
    "dropUser": ("missing", {}), "dropAllUsersFromDatabase": (1, {}),
    "grantRolesToUser": ("missing", ROLES), "revokeRolesFromUser": ("missing", ROLES),
    "usersInfo": ("missing", {}),
}


def admission():
    for label, _, cmd in envelopes(NAMES, NAMES):
        database = OTHER if cmd["$db"] == "admin" else DB
        yield label, [], {**cmd, "$db": database}
    for name, (_, fields) in NAMES.items():
        for i, target in enumerate([None, True, 1, 0, 2, {}, [], ["test"], "", "a.b", "a\0b"]):
            for j, options in enumerate([{}, {"help": True}, {"unknown": True}, {"maxTimeMS": -2}]):
                yield f"name-{name}-{i}-{j}", [], {name: target, **fields, **options}
        for j, options in enumerate([{}, {"help": True}, {"unknown": True}, {"readConcern": {"level": "majority"}}]):
            yield f"bare-{name}-{j}", [], {name: 1, **options}
    for db in ["local", "$external"]:
        yield f"special-{db}", [], {**CREATE, "$db": db}


def syntax():
    common = [None, False, True, {}, [], 1, 0, "x"]
    for key, values in [
        ("roles", [*common, [None], [1], [False], [[]], ["a\0b"], [{}], [{"role": "r"}], [{"db": "d"}],
                   [{"role": "read", "db": 1}], [{"role": 3, "db": "d"}]]),
        ("digestPassword", common), ("customData", common),
        ("pwd", [*common, "a\0b", "x\x07", "", Binary(b"private-test")]),
        ("authenticationRestrictions", [*common, [1], [{}], [{"other": 1}], [{"clientSource": 1}],
                                         [{"clientSource": []}], [{"serverAddress": [True]}]]),
        ("mechanisms", [*common, [1], [None], ["PLAIN"], ["MONGODB-X509"], [ONE], [TWO], [ONE, TWO]]),
    ]:
        for i, v in enumerate(values):
            for j, extra in enumerate([{}, {"help": True}, {"unknown": 1}, STRICT]):
                yield f"type-{key}-{i}-{j}", [RESET] if key == "pwd" else [], {
                    "createUser": USER, "roles": [], key: v, **extra}
    yield "clear", [RESET], {"usersInfo": 1}
    for i, v in enumerate([None, True, False, {}, [], 1, 0, 2, -1, 1.0, Int64(1), Decimal128("1"), "missing"]):
        for key in ["showPrivileges", "showCustomData", "showCredentials", "showAuthenticationRestrictions", "filter"]:
            for j, extra in enumerate([{}, {"help": True}]):
                yield f"flag-{key}-{i}-{j}", [], {"usersInfo": "nobody", key: v, **extra}
    users = [1, [], ["none"], {"user": USER, "db": DB}, {"user": USER}, {"db": DB}, {"other": 1},
             {"user": 1, "db": DB}, {"user": USER, "db": DB, "other": 1}, {"forAllDBs": False}, [None], [3]]
    for i, users_info in enumerate(users):
        for j, options in enumerate([{}, {"showPrivileges": True}, {"showAuthenticationRestrictions": True},
                                     {"showPrivileges": True, "filter": {}}, {"filter": {"foo": {"$bad": 1}}},
                                     {"help": True}]):
            yield f"info-{i}-{j}", [], {"usersInfo": users_info, **options}


def mutations():
    for i, opts in enumerate([{"mechanisms": []}, {"mechanisms": ["invalid"]}, {"pwd": ""},
                              {"pwd": "prohibited\x07"}, {"roles": ["unknown"]},
                              {"digestPassword": False}, {"digestPassword": False, "mechanisms": [TWO]},
                              {"mechanisms": [ONE, TWO]}, {"mechanisms": [TWO, ONE]}, {"mechanisms": [ONE, ONE]},
                              {"digestPassword": False, "mechanisms": [ONE]}]):
        yield f"password-{i}", [RESET], {**CREATE, **opts}
    yield "start", [RESET], CREATE
    yield "duplicate", [], CREATE
    for i, opts in enumerate([{}, {"roles": ["unknown"]}, {"roles": []}, {"customData": {"job": "qa"}},
                              {"authenticationRestrictions": [{"clientSource": ["127.0.0.1"]}]},
                              {"authenticationRestrictions": []}, {"digestPassword": True},
                              {"mechanisms": []}, {"mechanisms": [TWO]}, {"mechanisms": [ONE]},
                              {"mechanisms": ["unknown"]}, {"pwd": "", "mechanisms": [TWO]},
                              {"pwd": "changed-example", "mechanisms": [ONE]}, {"pwd": "replaced-example"}]):
        yield f"update-{i}", [], {"updateUser": USER, **opts}
    for command in ["grantRolesToUser", "revokeRolesFromUser"]:
        for i, values in enumerate([[], ["missing"], ["read", "read"], ["read", "missing"], ["read"]]):
            yield f"change-{command}-{i}", [], {command: USER, "roles": values}
    yield "drop", [], {"dropUser": USER}
    yield "drop-again", [], {"dropUser": USER}
    yield "external", [], {"createUser": "CN=test-mako", "roles": [], "$db": "$external"}
    yield "external-remove", [], {"dropUser": "CN=test-mako", "$db": "$external"}
    yield "many", [CREATE, {**CREATE, "createUser": "second"}], RESET
    yield "none", [], RESET


def wire():
    for name, (_, fields) in NAMES.items():
        for i, extra in enumerate([[(name, 1)], [("comment", 1), ("comment", 2)],
                                   [("help", False), ("help", True)], [("roles", []), ("roles", [])],
                                   [("pwd", "example"), ("pwd", "example")],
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
            conn[db].command(RESET)
        try:
            rows = []
            for series in [admission, syntax, mutations]:
                rows.extend(capture_commands(address, client, DB, series()))
            rows.extend(capture_wire(address, wire()))
            return rows
        finally:
            for db in [DB, OTHER]:
                conn[db].command(RESET)


def account_lifecycle(address, client):
    """Check random identifiers and verifiers locally and compare only public data."""
    def read(db, **opts):
        item, = db.command({"usersInfo": USER, **opts})["users"]
        return item

    def verifier(credential, mechanism):
        assert list(credential) == ["iterationCount", "salt", "storedKey", "serverKey"]
        rounds, width = (10000, 20) if mechanism == ONE else (15000, 32)
        assert credential["iterationCount"] == rounds
        for field, length in [("salt", width - 4), ("storedKey", width), ("serverKey", width)]:
            assert len(base64.b64decode(credential[field], validate=True)) == length

    rows = []
    with client(address) as conn:
        db = conn[DB]
        db.command(RESET)
        db.command({"dropAllRolesFromDatabase": 1})
        try:
            resource = {"db": DB, "collection": "events"}
            privilege = {"resource": resource, "actions": ["find"]}
            db.command({"createRole": "listener", "roles": [], "privileges": [privilege]})
            db.command({**CREATE, "roles": ["listener"], "customData": {"team": "events"}})
            first = read(db)
            assert "credentials" not in first and "pwd" not in first
            assert first["mechanisms"] == [ONE, TWO]
            uid = first.pop("userId")
            assert isinstance(uid, Binary) and uid.subtype == 4 and len(uid) == 16
            rows.append(first)
            initial = read(db, showCredentials=True)["credentials"]
            for mechanism in [ONE, TWO]:
                verifier(initial[mechanism], mechanism)
            details = read(db, showPrivileges=True)
            assert details["inheritedPrivileges"] == [privilege]
            assert details.pop("userId") == uid
            rows.append(details)
            db.command({"updateUser": USER, "mechanisms": [TWO]})
            assert read(db, showCredentials=True)["credentials"] == {TWO: initial[TWO]}
            try:
                db.command({"updateUser": USER, "mechanisms": [ONE, TWO]})
            except OperationFailure as error:
                assert error.code == 2
            else:
                raise AssertionError("mechanism added without a new password")
            db.command({"updateUser": USER, "pwd": "updated-example", "mechanisms": [TWO]})
            updated = read(db, showCredentials=True)
            assert updated["userId"] == uid
            changed = updated["credentials"][TWO]
            verifier(changed, TWO)
            assert all(initial[TWO][k] != changed[k] for k in ["salt", "serverKey", "storedKey"])
            db.command({"dropRole": "listener"})
            details = read(db, showPrivileges=True)
            assert details["roles"] == [] and details["inheritedPrivileges"] == []
            assert details.pop("userId") == uid
            rows.append(details)
            db.command({"grantRolesToUser": USER, "roles": ["read"]})
            db.command({"createUser": "other", "pwd": EXAMPLE, "roles": []})
            selected = db.command({"usersInfo": 1, "filter": {"customData.team": "events"}})["users"]
            assert [v["user"] for v in selected] == [USER]
            db.command({"dropUser": USER})
            db.command(CREATE)
            assert read(db)["userId"] != uid
            conn.drop_database(DB)
            assert read(db)["user"] == USER
        finally:
            db.command(RESET)
            db.command({"dropAllRolesFromDatabase": 1})
    return BSON.encode({"users": rows})


def user_commands_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    actual, expected = [account_lifecycle(address, client) for address in addresses]
    assert actual == expected, (BSON(actual).decode(), BSON(expected).decode())
    return checks + 1
