"""Exercise SFP assertions through a private TCP relay. No Atlas endpoint is used."""

from contextlib import contextmanager
from dataclasses import replace
import secrets
import subprocess
from urllib.parse import quote

import auth_target
import balance_proxy
import bsoncodec
import deadline_samples
import driver
from mongo80 import certificate_users, sfp_connectivity as model
from mongo80.terms import Violation, same_pattern


@contextmanager
def temporary_collection(db):
    """The control connection owns teardown even if the client under test fails."""
    name = "sfp_test_" + secrets.token_hex(12)
    try:
        yield name
    finally:
        db.drop_collection(name)


def zlib_in(admin):
    stats = admin.command({"serverStatus": 1})["network"]["compression"]
    return int(stats["zlib"]["decompressor"]["bytesIn"])


def client(adapter, port, ca, plan, password, collection):
    req = plan.steps[0].request
    method, mode = req["method"], req["variant"]
    uri = (f"mongodb://127.0.0.1:{port}/?directConnection=true&tls=true&tlsCAFile="
           + quote(str(ca), safe="") + "&serverSelectionTimeoutMS=5000&socketTimeoutMS=7500")
    if mode == "zlib":
        uri += "&compressors=zlib"
    setup = []
    users = []
    if method != model.ANON:
        opening = {"api": "mongoc_client_new_from_uri_with_error", "authMechanism": method}
        if method == model.X509:
            uri += "&tlsCertificateKeyFile=" + quote(str(ca.with_name("client.pem")), safe="")
            opening["authSource"] = "$external"
            users = [{"user": certificate_users.SUBJECT, "db": "$external"}]
        else:
            opening.update(authSource="admin", username=model.USER, password=password)
            users = [{"user": model.USER, "db": "admin"}]
        setup.append(opening)
    if mode == "api":
        setup.append({"api": "mongoc_client_set_server_api", "serverApi": {"version": "1"}})
    commands = [("admin", {"ping": 1}), ("admin", {"connectionStatus": 1})]
    if users:
        document = {"_id": 1, "marker": collection}
        commands += [(model.DB, {"insert": collection, "documents": [document]}),
                     (model.DB, {"find": collection, "filter": {"_id": 1}, "singleBatch": True})]
    requests = setup + [{"api": req["api"], "database": db, "command": cmd} for db, cmd in commands]
    calls = replace(plan, steps=plan.steps * len(requests))
    with driver._live_calls(adapter, uri, calls, lambda n: bsoncodec.encode(requests[n])) as advance:
        opened = [advance() for _ in setup]
        answers = [advance() for _ in commands]
    events = [event for answer in answers for event in answer["events"]]
    present = answers[1]["reply"].get("authInfo", {}).get("authenticatedUsers")
    passed = [r["success"] and r["reply"].get("ok") == 1 for r in answers]
    result = {"opened": all(r["success"] and not r["events"] for r in opened),
              "ping": passed[0], "status": passed[1], "identity": present == users,
              "users": len(present) if type(present) is list else -1,
              "commands": [e["name"] for e in events], "databases": [e["database"] for e in events],
              "versions": [e["command"].get("apiVersion", "absent") for e in events]}
    if users:
        write, read = (r["reply"] for r in answers[2:])
        result["inserted"] = (passed[2] and write.get("n") == 1 and not write.get("writeErrors")
                              and "writeConcernError" not in write)
        result["found"] = passed[3] and read.get("cursor", {}).get("firstBatch") == [document]
    return result


def observe(deployment, plan, adapter):
    if (not any(same_pattern(plan, p) for p in model.histories()) or deployment.target != "mongodb"
            or deployment.profile != model.PROFILE or type(deployment.port) is not int
            or not 0 < deployment.port < 65536 or deployment.trust != deployment.data / "transport" / "ca.pem"):
        raise ValueError("registered private application fixture required")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    method = plan.steps[0].request["method"]
    options = auth_target.settings(deployment.port, deployment.trust, single=True)
    try:
        auth_target.account(options)
        with MongoClient(**options) as control, balance_proxy.listener((deployment.port,), passthrough=True) as port:
            role = {"db": model.DB, "role": "readWrite"}
            password = None
            if method == model.SCRAM:
                password = secrets.token_hex(24)
                control.admin.command({"createUser": model.USER, "pwd": password,
                                       "mechanisms": [model.SCRAM], "roles": [role]})
            elif method == model.X509:
                control["$external"].command({"createUser": certificate_users.SUBJECT, "roles": [role]})
            before = zlib_in(control.admin)
            if method == model.ANON:
                result = client(adapter, port, deployment.trust, plan, None, None)
            else:
                db = control[model.DB]
                with temporary_collection(db) as collection:
                    result = client(adapter, port, deployment.trust, plan, password, collection)
                result["clean"] = collection not in db.list_collection_names()
            result["compressed"] = zlib_in(control.admin) > before
            return result
    except (ValueError, KeyError, OSError, RuntimeError, subprocess.SubprocessError, PyMongoError):
        raise Violation("private application matrix observation failed") from None


def validate(step, sample, compared):
    vectors = {"commands", "databases", "versions"}
    if (compared or type(sample) is not dict or set(sample) != set(step.expect)
            or type(sample["users"]) is not int or sample["users"] < -1
            or any(type(sample[k]) is not bool for k in set(sample) - vectors - {"users"})
            or any(type(sample[k]) is not list for k in vectors)
            or len({len(sample[k]) for k in vectors}) != 1
            or any(c not in model.COMMON + model.READ_WRITE for c in sample["commands"])
            or any(db not in ("admin", model.DB) for db in sample["databases"])
            or any(v not in ("absent", "1") for v in sample["versions"])):
        raise ValueError("invalid private application sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("missing private application sample")
    return result
