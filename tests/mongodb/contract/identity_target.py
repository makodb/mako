"""Observe two clients created from one URI with fresh, isolated local accounts."""

import secrets
import subprocess
from urllib.parse import quote

from mongo80 import scram_prose, session_identities as model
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
        raise ValueError("private identity fixture required")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    req = plan.steps[0].request
    options = auth_target.settings(deployment.port, deployment.trust, single=True)
    first, second = secrets.token_hex(24), secrets.token_hex(24)
    base = (f"mongodb://127.0.0.1:{deployment.port}/?directConnection=true&tls=true&tlsCAFile="
            + quote(str(deployment.trust), safe="") + "&serverSelectionTimeoutMS=5000&socketTimeoutMS=7500")
    try:
        auth_target.account(options)
        with MongoClient(**options) as control:
            for name, password in ((req["username"], first), (req["secondUser"], second)):
                control.admin.command({"createUser": name, "pwd": password,
                                       "mechanisms": list(scram_prose.ACCOUNTS[name]),
                                       "roles": [{"db": scram_prose.DATABASE, "role": "read"}]})
            before = scram_target.sample(control.admin)
            proc = subprocess.run([adapter, base], env=driver.adapter_env(adapter),
                                  input=bsoncodec.encode(dict(req, password=first, secondPassword=second)),
                                  capture_output=True, timeout=20)
            delta = scram_target.delta(before, scram_target.sample(control.admin))
    except (OSError, subprocess.SubprocessError, PyMongoError):
        raise Violation("private identity fixture unavailable") from None
    if proc.returncode:
        raise Violation("private identity client failed")
    row, = driver.decode_results(proc.stdout, 1)
    keys = ("users", "uriOwners", "calls", "sessionCalls", "foreignCalls", "invalidSession")
    return {**{k: row[k] for k in keys}, "discovery": delta["discovery"], "authenticated": delta["authenticated"]}


def validate(step, sample, compared):
    counts = {"discovery", "calls", "sessionCalls", "foreignCalls"}
    if (type(sample) is not dict or set(sample) != counts | {"users", "uriOwners", "invalidSession", "authenticated"}
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts)
            or type(sample["invalidSession"]) is not bool or type(sample["authenticated"]) is not dict
            or set(sample["authenticated"]) != set(scram_prose.MECHANISMS)
            or any(type(v) is not int or v < 0 for v in sample["authenticated"].values())
            or sample["calls"] < max(sample["sessionCalls"], sample["foreignCalls"])
            or type(sample["uriOwners"]) is not list or len(sample["uriOwners"]) != 2
            or any(v not in scram_prose.ACCOUNTS for v in sample["uriOwners"])
            or type(sample["users"]) is not list
            or any(type(group) is not list or any(type(row) is not dict or set(row) != {"user", "db"}
                                                  or row["user"] not in scram_prose.ACCOUNTS or row["db"] != "admin"
                                                  for row in group) for group in sample["users"])):
        raise ValueError("invalid identities or session counts")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete identity observation")
    return result
