"""Authentication envelopes and real SCRAM exchanges on disposable servers."""
import base64

from bson import BSON, Binary, Decimal128, Int64
from pymongo import MongoClient
from pymongo.errors import OperationFailure

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "auth_tests"
USER = "reader"
PWD = "example-only"
SHA1, SHA256 = "SCRAM-SHA-1", "SCRAM-SHA-256"
CREATE = {"createUser": USER, "pwd": PWD, "roles": ["read"]}
RESET = {"dropAllUsersFromDatabase": 1}
START = {"mechanism": SHA256, "payload": Binary(b"")}
CONT = {"conversationId": 1, "payload": Binary(b"")}
NAMES = {
    "authenticate": (1, {"mechanism": "MONGODB-X509"}),
    "saslStart": (1, START), "saslContinue": (1, CONT), "logout": (1, {}),
}


def admission():
    yield from envelopes(NAMES, NAMES)
    for name, (_, fields) in NAMES.items():
        for i, extra in enumerate([{}, {"unknown": 1}, {"help": True}, STRICT,
                                   {"writeConcern": {"w": 1}}, {"maxTimeMS": -1}]):
            yield f"missing-{name}-{i}", [], {name: 1, **extra}
        for key in ["autoAuthorize", "db", "mechanism", "conversationId", "options", "payload",
                    "skipEmptyExchange", "user", "pwd", "nonce", "key", "mechanismProperties"]:
            yield f"extra-{name}-{key}", [], {name: 1, **fields, key: True, "help": True}


def syntax():
    values = [None, True, False, [], {}, "x", "", 1, 0, -1, 1.5, Int64(4), Decimal128("1"),
              2 ** 40, Binary(b""), Binary(b"abc", 1), Binary(b"xyz", 128)]
    for name, keys in [("authenticate", ["user", "mechanism"]), ("saslStart", ["mechanism", "options",
                       "autoAuthorize", "payload"]), ("saslContinue", ["payload", "conversationId"])]:
        for key in keys:
            for i, value in enumerate(values):
                for j, extra in enumerate([{"help": True}, {"unknown": True}]):
                    yield f"field-{name}-{key}-{i}-{j}", [], {name: 1, **NAMES[name][1], key: value, **extra}
    for mechanism in [SHA1, SHA256, "MONGODB-X509", "PLAIN", "MONGODB-CR", "other", ""]:
        for db in [DB, "$external"]:
            yield f"mechanism-{mechanism}-{db}", [], {"saslStart": 1, **START, "mechanism": mechanism, "$db": db}
    for i, value in enumerate(["not-base64", "ab", "abcd", "dA==", "", "!!", Binary(b"n,,n=reader,r=a"),
                               Binary(b"invalid"), Binary(b"n,,n=absent,r=examplenonce0123456789")]):
        yield f"payload-{i}", [], {"saslStart": 1, **START, "payload": value}
    for i, opts in enumerate([{"skipEmptyExchange": True}, {"skipEmptyExchange": None}, {"other": 1},
                              {"skipEmptyExchange": "yes"}, {"skipEmptyExchange": False}]):
        yield f"options-{i}", [], {"saslStart": 1, **START, "options": opts}
    for enabled, disabled in [(SHA1, SHA256), (SHA256, SHA1)]:
        yield f"absent-{disabled}", [RESET, {**CREATE, "mechanisms": [enabled]}], {
            "saslStart": 1, "mechanism": disabled, "payload": Binary(b"n,,n=reader,r=examplenonce12345")}
    yield "cleanup", [], RESET
    for name in ["hello", "isMaster", "ismaster"]:
        for field, bad in [
            ("saslSupportedMechs", [None, 1, True, [], "", "noDot", {}, {"user": USER}, {"db": DB},
                                    {"user": 1, "db": DB}, {"db": 1, "user": USER},
                                    {"db": DB, "user": USER, "other": 1}]),
            ("speculativeAuthenticate", [1, False, [], "x", {}, {"ping": 1}, {"saslContinue": 1}]),
        ]:
            for i, value in enumerate(bad):
                yield f"invalid-{name}-{field}-{i}", [], {name: 1, field: value}


def wire():
    for name, (target, fields) in NAMES.items():
        for i, extra in enumerate([[(name, 1)], [("comment", 1), ("comment", 2)],
                                   [("help", False), ("help", True)], [("payload", Binary(b""))],
                                   [("mechanism", SHA1)], [("conversationId", 1)],
                                   [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))]]):
            body = rawdoc([(name, target), *fields.items(), *extra, ("$db", DB)]).raw
            yield f"raw-{name}-{i}", frame(body, i % 2)
        for i, opts in enumerate([{}, STRICT, {"help": True}, {"maxTimeMS": -1}]):
            body = BSON.encode({name: target, **fields, **opts, "$db": DB})
            yield f"sequence-{name}-{i}", frame(body, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        conn[DB].command(RESET)
    rows = capture_commands(address, client, DB, admission())
    rows.extend(capture_commands(address, client, DB, syntax()))
    rows.extend(capture_wire(address, wire()))
    return rows


def authenticated(address, username=USER, password=PWD, **kwargs):
    return MongoClient(address, username=username, password=password, authSource=DB,
                       maxPoolSize=1, directConnection=True, retryWrites=False, **kwargs)


def status(db, privileges=False):
    info = db.command({"connectionStatus": 1, "showPrivileges": privileges})["authInfo"]
    # The server iterates unordered sets of role and resource names.
    info["authenticatedUserRoles"].sort(key=lambda v: (v["db"], v["role"]))
    if privileges:
        info["authenticatedUserPrivileges"].sort(key=lambda v: BSON.encode(v["resource"]))
    return info


def rejected(call, code=18):
    try:
        call()
    except OperationFailure as exc:
        assert exc.code == code, (exc.code, code)
    else:
        raise AssertionError(f"expected server error {code}")


def verify_scram(address, client):
    from pymongo.synchronous import auth as driver
    from pymongo.server_api import ServerApi
    from unittest.mock import patch

    who = {"user": USER, "db": DB}
    qualified = f"{DB}.{USER}"
    rows = []
    with client(address) as control:
        db = control[DB]
        db.command(RESET)
        db.command({"dropAllRolesFromDatabase": 1})
        try:
            assert "saslSupportedMechs" not in db.command({"hello": 1, "saslSupportedMechs": qualified})
            db.command(CREATE)
            for value in [qualified, who]:
                methods = db.command({"hello": 1, "saslSupportedMechs": value})["saslSupportedMechs"]
                # 8.0.38 varies declaration order between process starts.
                assert sorted(methods) == [SHA1, SHA256]
                rows.append(sorted(methods))

            def reject(code=18, **opts):
                with authenticated(address, **opts) as conn:
                    rejected(lambda: conn.admin.command("ping"), code)

            reject(password="wrong-example")
            for mechanism in [None, SHA1, SHA256]:
                options = {"authMechanism": mechanism} if mechanism else {}
                with authenticated(address, **options) as conn:
                    info = status(conn[DB], True)
                    assert info["authenticatedUsers"] == [who]
                    assert info["authenticatedUserRoles"] == [{"role": "read", "db": DB}]
                    assert any("find" in v["actions"] for v in info["authenticatedUserPrivileges"])
                    rows.append(info)
                    assert not status(db)["authenticatedUsers"]
                    conn.admin.command("logout")
                    assert status(conn[DB], True) == info
                    conn[DB].command("logout")
                    assert status(conn[DB]) == status(db)
            with authenticated(address, server_api=ServerApi("1", strict=True)) as strict:
                assert strict.admin.command("ping")["ok"] == 1

            # Let the pinned driver generate and verify both proofs. Exercise
            # its older three-step path by changing only the negotiation flag.
            original = driver._authenticate_scram_start
            starts = []

            def legacy_start(*args, **kwargs):
                nonce, first, body = original(*args, **kwargs)
                body["options"] = {"skipEmptyExchange": False}
                starts.append(body["mechanism"])
                return nonce, first, body

            with patch.object(driver, "_authenticate_scram_start", legacy_start):
                with authenticated(address, authMechanism=SHA256) as conn:
                    assert status(conn[DB])["authenticatedUsers"] == [who]
                assert starts and all(v == SHA256 for v in starts)

            first = b"n,,n=reader,r=exampleClientNonceForTest123"
            start = {"saslStart": 1, "mechanism": SHA256, "payload": Binary(first)}
            for encoded in [False, True]:
                body = {**start, "payload": base64.b64encode(first).decode()} if encoded else start
                spec = db.command({"hello": 1, "speculativeAuthenticate": {**body, "db": DB}})
                challenge = spec["speculativeAuthenticate"]
                assert list(challenge) == ["conversationId", "done", "payload"]
                assert challenge["conversationId"] == 1 and challenge["done"] is False
                data = challenge["payload"]
                assert isinstance(data, str if encoded else bytes)
                if encoded:
                    data = base64.b64decode(data, validate=True)
                assert data.startswith(b"r=exampleClientNonceForTest123") and data.endswith(b",i=15000")
                assert len(base64.b64decode(data.split(b",s=")[1].split(b",")[0], validate=True)) == 28
                assert db.command(body)["payload"] != challenge["payload"]
                rejected(lambda: db.command({"saslContinue": 1, **CONT, "conversationId": 2}), 17)
                rejected(lambda: db.command({"saslContinue": 1, **CONT}), 17)
                assert not status(db)["authenticatedUsers"]

            db.command({"updateUser": USER, "mechanisms": [SHA1]})
            assert db.command({"hello": 1, "saslSupportedMechs": qualified})["saslSupportedMechs"] == [SHA1]
            reject(334, authMechanism=SHA256)
            with authenticated(address) as conn:
                assert status(conn[DB])["authenticatedUsers"] == [who]
                db.command({"updateUser": USER, "pwd": "updated-example", "roles": ["readWrite"]})
                assert status(conn[DB])["authenticatedUserRoles"] == [{"role": "readWrite", "db": DB}]
                reject()
                db.command({"dropUser": USER})
                db.command(CREATE)
                assert not status(conn[DB])["authenticatedUsers"]

            allow = [{"clientSource": ["127.0.0.0/8"], "serverAddress": ["127.0.0.1"]}]
            deny = [{"serverAddress": ["192.0.2.0/24"]}]
            db.command({"createRole": "readerRole", "roles": ["read"], "privileges": [],
                        "authenticationRestrictions": allow})
            db.command({"updateUser": USER, "roles": ["readerRole"], "authenticationRestrictions": allow})
            with authenticated(address) as conn:
                info = status(conn[DB], True)
                assert {r["role"] for r in info["authenticatedUserRoles"]} == {"readerRole", "read"}
                rows.append(info)
                db.command({"updateRole": "readerRole", "authenticationRestrictions": deny})
                assert not status(conn[DB])["authenticatedUsers"]
            reject()
            db.command({"updateUser": USER, "roles": [], "authenticationRestrictions": deny})
            reject()

            # Include a SASLprep mapping and SCRAM escaping in the same exchange.
            escaped = "a.b,c=d"
            db.command({**CREATE, "createUser": escaped, "pwd": "exam\u00adple"})
            with authenticated(address, escaped, "example", authMechanism=SHA256) as conn:
                users = status(conn[DB])["authenticatedUsers"]
                assert users == [{"user": escaped, "db": DB}]
                rows.append(users)
        finally:
            db.command(RESET)
            db.command({"dropAllRolesFromDatabase": 1})
    return rows


def authentication_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    actual, expected = [verify_scram(address, client) for address in addresses]
    assert BSON.encode({"rows": actual}) == BSON.encode({"rows": expected}), (actual, expected)
    return count + len(expected)
