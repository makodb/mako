"""Endpoint-specific parameter scope, command help and collection metadata."""
import secrets

from command_discovery import parameter_names
from parameter_cases import NAMES
from retry_writes import send
import server_features
import gated_commands_cases


def parameters(conn, direct, address):
    results = []
    selected, runtime = parameter_names(True)
    for name in NAMES:
        reply = send(address, {"getParameter": {"showDetails": True}, name: 1, "$db": "admin"})
        if name in selected:
            assert reply[name]["settableAtRuntime"] == (name in runtime)
            results.append((name, reply[name]))
            continue
        assert reply["code"] == 72
        before = direct.admin.command({"getParameter": 1, name: 1})[name]
        change = send(address, {"setParameter": 1, name: before, "$db": "admin"})
        assert change["code"] == 72
        assert direct.admin.command({"getParameter": 1, name: 1})[name] == before
        results.append((name, reply["errmsg"], change["errmsg"]))

    for name, new in [("allowDiskUseByDefault", False), ("writePeriodicNoops", False),
                      ("scramIterationCount", 12345), ("scramSHA256IterationCount", 15555)]:
        get = {"getParameter": 1, name: 1}
        for setter, observer in [(conn, direct), (direct, conn)]:
            old = setter.admin.command(get)[name]
            assert old != new
            prior = observer.admin.command(get)[name]
            reply = setter.admin.command({"setParameter": 1, name: new})
            try:
                assert reply["was"] == old
                assert setter.admin.command(get)[name] == new
                assert observer.admin.command(get)[name] == prior
                results.append((name, old, prior))
                if name.startswith("scram"):
                    user = "role_probe_" + secrets.token_hex(6)
                    conn.admin.command({"createUser": user, "pwd": secrets.token_urlsafe(24), "roles": []})
                    try:
                        info = conn.admin.command({"usersInfo": user, "showCredentials": True})
                        credentials = info["users"][0]["credentials"]
                        counts = {key: value["iterationCount"] for key, value in credentials.items()}
                        field = "SCRAM-SHA-256" if "256" in name else "SCRAM-SHA-1"
                        assert counts[field] == direct.admin.command(get)[name]
                        results.append((name, counts))
                    finally:
                        conn.admin.command({"dropUser": user})
            finally:
                assert setter.admin.command({"setParameter": 1, name: old})["was"] == new
    return results


def help_replies(conn, direct, address):
    results = []
    coll = conn.shop.discovery_options
    coll.insert_one({"_id": 1})
    host = direct.admin.command("hello")["me"]
    try:
        for endpoint in [host, address]:
            for target in [1, "", coll.name, "missing"]:
                for flag in [True, 1, False, "yes"]:
                    for fields in [{}, {"unknown": True}, {"index": True}, {"maxTimeMS": -1},
                                   {"readConcern": {"level": "majority"}}, {"writeConcern": "bad"},
                                   {"apiVersion": "1", "apiStrict": True}]:
                        reply = send(endpoint, {"collMod": target, "help": flag, **fields, "$db": "shop"})
                        results.append((reply["ok"], reply.get("code"), reply.get("errmsg"), reply.get("help")))
            reply = send(endpoint, {"collMod": coll.name, "help": True, "validator": {"z": 1}, "$db": "shop"})
            assert reply["ok"] and reply["help"]
            assert "validator" not in coll.options()
        coll.insert_one({"_id": 2})
        assert coll.count_documents({}) == 2
    finally:
        coll.drop()
    return results


def run(conn, direct, address):
    member = direct.admin.command("hello")["me"]
    return (parameters(conn, direct, address) + help_replies(conn, direct, address) +
            server_features.check(conn, direct) + gated_commands_cases.topology(address) +
            gated_commands_cases.topology(member))
