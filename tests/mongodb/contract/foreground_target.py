"""Compare server-assigned connection IDs and aggregate successful logins around a C client scan."""

from dataclasses import replace
import secrets
import time
from urllib.parse import quote

from mongo80 import foreground_checks as model
from mongo80.terms import Long, same_pattern, Violation
import auth_target
import bsoncodec
import deadline_samples
import driver
import scram_target


def identified(reply):
    connection = reply.get("reply", {}).get("connectionId")
    if reply.get("success") is True and type(connection) in (int, Long) and connection > 0:
        return int(connection)
    return None


def read(reply, database):
    fields = reply.get("reply", {})
    return (reply.get("success") is True and fields.get("db") == database and fields.get("objects") == 1
            and [e["name"] for e in reply["events"]] == ["dbStats"])


def observe(deployment, plan, adapter):
    if (not any(same_pattern(plan, p) for p in model.histories())
            or deployment.profile != plan.profile or deployment.target != "mongodb"
            or type(deployment.port) is not int or not 0 < deployment.port < 65536
            or deployment.trust != deployment.data / "transport" / "ca.pem"):
        raise ValueError("private authenticated foreground scanner required")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    step, = plan.steps
    req = step.request
    db, mechanism = req["database"], req["authMechanism"]
    settings = auth_target.settings(deployment.port, deployment.trust, single=True)
    uri = (f"mongodb://127.0.0.1:{deployment.port}/?directConnection=true&tls=true&tlsCAFile="
           + quote(str(deployment.trust), safe="")
           + f"&appName={req['appname']}&serverMonitoringMode=poll&heartbeatFrequencyMS={req['heartbeatMS']}"
           + "&serverSelectionTryOnce=false&serverSelectionTimeoutMS=7500&socketTimeoutMS=6000&retryReads=false")
    opener = {k: req[k] for k in ("api", "authSource", "authMechanism", "username")}
    hello = {"api": "mongoc_client_command_simple", "database": "admin", "command": {"hello": 1}}
    stats = {"api": "mongoc_client_command_simple", "database": db, "command": {"dbStats": 1}}
    batch = replace(plan, steps=tuple(replace(step, request=call) for call in
                                      (opener, stats, hello, stats, stats, hello)))
    password = secrets.token_hex(24)

    def message(i):
        call = batch.steps[i].request
        return bsoncodec.encode(dict(call, password=password) if not i else call)

    def count(admin):
        return scram_target.sample(admin)["authenticated"][mechanism]

    try:
        auth_target.account(settings)
        with MongoClient(**settings) as control:
            admin = control.admin
            control[db].sample.insert_one({"_id": 1})
            admin.command({"createUser": req["username"], "pwd": password, "mechanisms": [mechanism],
                           "roles": [{"db": db, "role": "read"}]})
            initial = count(admin)
            with driver._live_calls(adapter, uri, batch, message) as issue:
                opened = issue()
                before, first = read(issue(), db), identified(issue())
                enabled = admin.command(req["enable"]) if "enable" in req else None
                try:
                    # Only the driver's heartbeat uses hello while this control is enabled.
                    time.sleep(req["holdMS"] / 1000)
                    during = read(issue(), db)
                finally:
                    disabled = admin.command(req["disable"]) if enabled else None
                after, last = read(issue(), db), identified(issue())
                logins = count(admin) - initial
    except PyMongoError:
        raise Violation("private foreground monitoring setup failed") from None
    return {"opened": opened.get("success") is True and opened.get("events") == [],
            "faults": int(disabled["count"]) - int(enabled["count"]) if enabled else 0,
            "before": before, "during": during, "after": after, "logins": logins,
            "identified": first is not None and last is not None,
            "sameConnection": first is not None and first == last, "healthyAfter": last is not None}


def validate(step, sample, compared):
    flags = {"opened", "before", "during", "after", "identified", "sameConnection", "healthyAfter"}
    counts = {"faults", "logins"}
    if (type(sample) is not dict or set(sample) != flags | counts
            or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts)
            or sample["sameConnection"] and not sample["identified"]
            or sample["identified"] and not sample["healthyAfter"]):
        raise ValueError("inconsistent foreground check")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete foreground checks")
    return result
