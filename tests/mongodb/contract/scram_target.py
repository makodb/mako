"""Observe negotiation through aggregate counters on a private, single-client fixture."""

import secrets
import subprocess
from urllib.parse import quote

import auth_target
import bsoncodec
import driver
from mongo80 import scram_prose as model
from mongo80.terms import Violation


def setup(case, nonce):
    user, variant = case["user"], case["variant"]
    if user in model.PREPARE:
        # The public normalization pairs get the same fresh ASCII suffix on both sides.
        names = {"ascii": "IX", "roman": "\u2168"}
        saved = {"ascii": "IX", "roman": "\u2163"}
        accounts = [(names[k], saved[k] + nonce, [model.SHA256]) for k in names]
        supplied = "I" + ("\u00ad" if variant == "soft_hyphen" else "") + ("X" if user == "ascii" else "V")
        return accounts, names[user], supplied + nonce
    accounts = [(k, k + nonce, list(methods)) for k, methods in model.ACCOUNTS.items()]
    return accounts, user, user + nonce


def opening(case, name, supplied):
    req = {"api": "mongoc_client_new_from_uri_with_error", "authSource": "admin"}
    if "mechanism" in case:
        req["authMechanism"] = case["mechanism"]
    if case["method"] == "uri":
        name, supplied = quote(name, safe=""), quote(supplied, safe="")
        req["encodedLogin"] = True
    return dict(req, username=name, password=supplied)


def sample(admin, *, include_attempts=False):
    stats = admin.command({"serverStatus": 1})["security"]["authentication"]
    rows = stats["mechanisms"]
    result = {"discovery": int(stats["saslSupportedMechsReceived"]),
              "speculative": {k: int(rows[k]["speculativeAuthenticate"]["received"]) for k in model.MECHANISMS},
              "authenticated": {k: int(rows[k]["authenticate"]["successful"]) for k in model.MECHANISMS}}
    if include_attempts:
        result["attempts"] = {k: int(rows[k]["authenticate"]["received"]) for k in model.MECHANISMS}
    return result


def delta(before, after):
    return {k: delta(before[k], v) if type(v) is dict else v - before[k] for k, v in after.items()}


def private_fixture(deployment, plan):
    return (deployment.profile == plan.profile and deployment.target in ("mongodb", "memory", "durable")
            and type(deployment.port) is int and 0 < deployment.port < 65536
            and deployment.trust == deployment.data / "transport" / "ca.pem")


def observe(deployment, plan, adapter):
    if not model.registered(plan) or not private_fixture(deployment, plan):
        raise ValueError("registered private SCRAM deployment required")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    options = auth_target.settings(deployment.port, deployment.trust, single=True)
    case = plan.steps[0].request["loginCase"]
    accounts, name, supplied = setup(case, secrets.token_hex(24))
    base = (f"mongodb://127.0.0.1:{deployment.port}/?directConnection=true&tls=true&tlsCAFile="
            + quote(str(deployment.trust), safe="")
            + "&retryReads=false&serverSelectionTimeoutMS=5000&connectTimeoutMS=5000&socketTimeoutMS=7500")
    payload = bsoncodec.encode(opening(case, name, supplied)) + bsoncodec.encode(plan.steps[0].request)
    try:
        auth_target.account(options)
        with MongoClient(**options) as client:
            client[model.DATABASE].sample.insert_one({"_id": 1})
            for user, password, mechanisms in accounts:
                client.admin.command({"createUser": user, "pwd": password, "mechanisms": mechanisms,
                                      "roles": [{"db": model.DATABASE, "role": "read"}]})
            before = sample(client.admin)
            proc = subprocess.run([adapter, base], env=driver.adapter_env(adapter), input=payload,
                                  capture_output=True, timeout=20)
            counters = delta(before, sample(client.admin))
    except (PyMongoError, subprocess.SubprocessError, OSError):
        raise Violation("private mechanism fixture unavailable") from None
    if proc.returncode:
        raise Violation("private SCRAM adapter failed")
    opened, actual = driver.decode_results(proc.stdout, 2)
    actual["opened"] = opened.get("success") is True and opened.get("events") == []
    actual["counters"] = counters
    error = actual.pop("error", None)
    if error is not None:
        actual["authenticationError"] = error.get("authenticationError")
    return actual
