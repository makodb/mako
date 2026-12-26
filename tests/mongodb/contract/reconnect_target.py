"""Only observe server identities and public counters, never derived SCRAM material."""

from dataclasses import replace
import secrets
import subprocess
from urllib.parse import quote

from mongo80 import scram_prose, scram_reconnect as model
from mongo80.terms import same_pattern, Violation
import auth_target
import bsoncodec
import deadline_samples
import driver
import scram_target


def observe(deployment, plan, adapter):
    if (not any(same_pattern(plan, p) for p in model.histories())
            or deployment.profile != plan.profile or deployment.target != "mongodb"
            or type(deployment.port) is not int or not 0 < deployment.port < 65536
            or deployment.trust != deployment.data / "transport" / "ca.pem"):
        raise ValueError("private reconnect fixture required")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    step, = plan.steps
    req = step.request
    options = auth_target.settings(deployment.port, deployment.trust, single=True)
    original = secrets.token_hex(24)
    current = original
    user = req["username"]
    base = (f"mongodb://127.0.0.1:{deployment.port}/?directConnection=true&tls=true&tlsCAFile="
            + quote(str(deployment.trust), safe="") + "&serverSelectionTimeoutMS=5000&socketTimeoutMS=7500")
    result = {"opened": [], "success": [], "users": [], "commands": []}
    calls = replace(plan, steps=plan.steps * (2 * len(req["mechanisms"])))

    def request(index):
        if index % 2:
            return bsoncodec.encode({"api": "mongoc_database_command_simple", "database": "admin",
                                     "command": {"connectionStatus": 1}})
        case = {"method": "settings", "mechanism": req["mechanisms"][index // 2]}
        return bsoncodec.encode(scram_target.opening(case, user, current))

    try:
        auth_target.account(options)
        with MongoClient(**options) as control:
            admin = control.admin
            admin.command({"createUser": user, "pwd": original, "mechanisms": list(scram_prose.MECHANISMS),
                           "roles": [{"db": scram_prose.DATABASE, "role": "read"}]})
            before = scram_target.sample(admin)
            with driver._live_calls(adapter, base, calls, request) as advance:
                for i in range(len(req["mechanisms"])):
                    if i == 1 and req["updateBeforeSecond"]:
                        if req["updateBeforeSecond"] == "new":
                            current = secrets.token_hex(24)
                        admin.command({"updateUser": user, "pwd": current})
                    opened, actual = advance(), advance()
                    result["opened"].append(opened["success"] and opened["events"] == [])
                    result["success"].append(actual["success"])
                    result["users"].append(actual.get("reply", {}).get("authInfo", {}).get("authenticatedUsers", []))
                    result["commands"].append([e["name"] for e in actual["events"]])
            change = scram_target.delta(before, scram_target.sample(admin))
    except (ValueError, OSError, subprocess.SubprocessError, PyMongoError):
        raise Violation("private reconnect fixture unavailable") from None
    return {**result, "discovery": change["discovery"], "authenticated": change["authenticated"]}


def validate(step, sample, compared):
    n = len(step.request["mechanisms"])
    arrays = {"opened", "success", "users", "commands"}
    if (type(sample) is not dict or set(sample) != arrays | {"discovery", "authenticated"}
            or any(type(sample[k]) is not list or len(sample[k]) != n for k in arrays)
            or any(type(b) is not bool for b in sample["opened"] + sample["success"])
            or any(type(v) is not list or any(type(name) is not str for name in v) for v in sample["commands"])
            or any(type(group) is not list or any(type(row) is not dict or set(row) != {"user", "db"}
                                                  or any(type(v) is not str for v in row.values())
                                                  for row in group) for group in sample["users"])
            or type(sample["discovery"]) is not int or sample["discovery"] < 0
            or type(sample["authenticated"]) is not dict or set(sample["authenticated"]) != set(scram_prose.MECHANISMS)
            or any(type(v) is not int or v < 0 for v in sample["authenticated"].values())):
        raise ValueError("invalid reconnect sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete reconnect sample")
    return result
