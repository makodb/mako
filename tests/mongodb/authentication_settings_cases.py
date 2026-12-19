"""Compare authentication settings, verifier lifetime and login counters.

Use one database across restarts with different enabled mechanisms. Compare
iteration counts without saving or printing salts, keys or SASL transcripts.
"""
import json
import os
from pathlib import Path
import tempfile

from pymongo import MongoClient

from authorization_cases import ADMIN, DB, PWD, command, endpoint, expect_denied, grant, login
from integration import client

SHA1, SHA256 = METHODS = ["SCRAM-SHA-1", "SCRAM-SHA-256"]
ITERATIONS = {"scramIterationCount": 5201, "scramSHA256IterationCount": 5502}
PARAMETERS = {**dict.fromkeys(ITERATIONS, 1), "authenticationMechanisms": 1, "enableLocalhostAuthBypass": 1}


def account(addr, name="reader", password=PWD, **options):
    return MongoClient(addr, username=name, password=password, authSource=DB,
                       directConnection=True, retryWrites=False, maxPoolSize=1,
                       serverSelectionTimeoutMS=5000, socketTimeoutMS=10000, **options)


def counts(admin, user):
    result = admin.client[DB].command({"usersInfo": user, "showCredentials": True})
    credentials = result["users"][0]["credentials"]
    return {method: value["iterationCount"] for method, value in credentials.items()}


def parameters(root):
    return root.admin.command({"getParameter": {"showDetails": True}, **PARAMETERS})


def counters(admin):
    stats = admin.command({"serverStatus": 1, "none": True, "security": True})["security"]["authentication"]
    assert stats["totalAuthenticationTimeMicros"] > 0
    values = {"queries": stats["saslSupportedMechsReceived"]}
    for method, counts in stats["mechanisms"].items():
        for category in ["clusterAuthenticate", "authenticate", "speculativeAuthenticate"]:
            for field in ["received", "successful"]:
                values[(method, category, field)] = counts[category][field]
    return values


def attempts(rows, addr, root):
    before = counters(root.admin)
    for method in [None, *METHODS]:
        settings = {"authMechanism": method} if method else {}
        with account(addr, **settings) as conn:
            assert conn[DB].items.find_one() == {"_id": 1}
            expect_denied(conn[DB], {"drop": "items"})
        with account(addr, password="invalid", **settings) as conn:
            result = command(conn.admin, {"ping": 1})
            assert result.get("code") == 18, result
    after = counters(root.admin)
    delta = {key: after[key] - value for key, value in before.items()}
    assert delta["queries"] == 2, delta
    for method, successes in [(SHA1, 1), (SHA256, 2)]:
        for category in ["authenticate", "speculativeAuthenticate"]:
            assert delta[method, category, "received"] == successes * 2, delta
            assert delta[method, category, "successful"] == successes, delta
    rows["login-counters"] = delta


def passwords(rows, addr, root):
    admin = root.admin
    rows["initial"] = parameters(root)
    grant(root, "reader", ["read"])
    grant(root, "old", ["read"])
    root[DB].items.insert_one({"_id": 1})
    initial = counts(admin, "reader")
    assert initial == dict(zip(METHODS, ITERATIONS.values()))
    rows["runtime"] = admin.command({"setParameter": 1, "scramSHA256IterationCount": 6201,
                                     "scramIterationCount": 6102})
    rows["after"] = parameters(root)
    root[DB].command({"updateUser": "old", "customData": {"changed": True}})
    assert counts(admin, "reader") == counts(admin, "old") == initial
    root[DB].command({"updateUser": "reader", "pwd": PWD})
    assert counts(admin, "reader") == {SHA1: 6102, SHA256: 6201}
    grant(root, "new", ["read"])
    assert counts(admin, "new") == counts(admin, "reader")
    rows["new-counts"] = counts(admin, "new")
    rows["invalid"] = command(admin, {"setParameter": 1, "scramIterationCount": 4999})
    assert rows["invalid"]["code"] == 2
    assert parameters(root) == rows["after"]
    attempts(rows, addr, root)
    for name in ["old", "new"]:
        with account(addr, name) as conn:
            assert conn[DB].items.count_documents({}) == 1


def restricted(rows, addr, root, method):
    db = root[DB]
    disabled = SHA1 if method == SHA256 else SHA256
    rows["enabled-" + method] = parameters(root)
    assert counts(root.admin, "old") == dict(zip(METHODS, ITERATIONS.values()))
    hello = root.admin.command({"hello": 1, "saslSupportedMechs": DB + ".reader"})
    assert hello["saslSupportedMechs"] == [method]
    grant(root, method, ["read"])
    assert counts(root.admin, method) == {method: 10000 if method == SHA1 else 15000}
    for names in [[disabled], METHODS]:
        result = command(db, {"createUser": "deny", "pwd": PWD, "roles": [], "mechanisms": names})
        assert result["code"] == 2
        rows["disabled-" + method + str(len(names))] = result
    with account(addr) as conn:
        assert conn[DB].items.find_one() == {"_id": 1}
    with account(addr, authMechanism=disabled) as conn:
        result = command(conn.admin, {"ping": 1})
        assert result["code"] == (334 if disabled == SHA1 else 18), result
        rows["login-" + method] = result


def observe(binary, reference, log):
    rows = {}
    with tempfile.TemporaryDirectory(prefix="mongo-auth-settings-") as name:
        data = Path(name)
        args = [arg for key, value in ITERATIONS.items() for arg in ["--setParameter", f"{key}={value}"]]
        with endpoint(binary, data, log, reference, args) as (addr, digest):
            with client(addr) as anon:
                anon.admin.command(ADMIN)
            with login(addr) as root:
                passwords(rows, addr, root)
        for method in METHODS:
            args = ["--setParameter", "authenticationMechanisms=" + method,
                    "--setParameter", "enableLocalhostAuthBypass=false"]
            with endpoint(binary, data, log, reference, args) as (addr, second):
                assert digest == second
                with login(addr) as root:
                    restricted(rows, addr, root, method)
        with endpoint(binary, data, log, reference) as (addr, third):
            assert digest == third
            with login(addr) as root:
                rows["restored"] = parameters(root)
                assert counts(root.admin, "reader") == {SHA1: 6102, SHA256: 6201}
                for method in METHODS:
                    with account(addr, method) as conn:
                        assert conn[DB].items.count_documents({}) == 1
    return rows, digest


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("authentication settings tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-auth-settings"
    results.mkdir(exist_ok=True)
    with (results / "mongo.log").open("w") as log:
        expected, _ = observe(paths["mongod"], True, log)
    with (results / "mako.log").open("w") as log:
        actual, digest = observe(target / "debug/mako-mongodb", False, log)
    diff = [(k, actual.get(k), expected.get(k)) for k in actual.keys() | expected.keys() if actual.get(k) != expected.get(k)]
    assert not diff, sorted(diff)[:10]
    print(json.dumps({"binary_sha256": digest, "settings_checks": len(expected),
                      "login_counters": True, "durable_restart": True}))


if __name__ == "__main__":
    main()
