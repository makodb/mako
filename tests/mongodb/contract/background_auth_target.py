"""Use server counters on a fresh TLS fixture, without inspecting authentication messages."""

import secrets
from urllib.parse import quote

import auth_target
import bsoncodec
import driver
from mongo80 import background_auth as model, scram_prose
from mongo80.terms import Violation
from scram_target import delta, sample


def observe(deployment, plan, adapter):
    if (not model.registered(plan) or deployment.profile != plan.profile or deployment.target != "mongodb"
            or type(deployment.port) is not int or not 0 < deployment.port < 65536
            or deployment.trust != deployment.data / "transport" / "ca.pem"):
        raise ValueError("private authenticated monitor schedule required")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    fixture = plan.steps[0].request
    user, mechanism = fixture["account"], fixture["explicit"]
    password = secrets.token_hex(24)
    uri = (f"mongodb://127.0.0.1:{deployment.port}/?directConnection=true&tls=true&tlsCAFile="
           + quote(str(deployment.trust), safe="")
           + f"&serverMonitoringMode=poll&heartbeatFrequencyMS={fixture['heartbeatMS']}"
           + f"&maxPoolSize={fixture['poolSize']}&serverSelectionTimeoutMS=5000&socketTimeoutMS=5000")
    options = auth_target.settings(deployment.port, deployment.trust, single=True)
    schedule = model.client(plan.index)

    def request(index):
        call = fixture["calls"][index]
        if not index:
            # The per-test login is delivered only over the private input channel.
            call = dict(call, username=user, password=password, authSource="admin")
            if mechanism:
                call["authMechanism"] = mechanism
        return bsoncodec.encode(call)

    try:
        auth_target.account(options)
        with MongoClient(**options) as admin:
            admin[scram_prose.DATABASE].sample.insert_one({"_id": 1})
            admin.admin.command({"createUser": user, "pwd": password,
                                 "mechanisms": list(scram_prose.ACCOUNTS[user]),
                                 "roles": [{"db": scram_prose.DATABASE, "role": "read"}]})
            baseline = sample(admin.admin, include_attempts=True)
            with driver._live_calls(adapter, uri, schedule, request, heartbeat_pool=True) as advance:
                rows = [advance() for _ in range(5)]
                before = sample(admin.admin, include_attempts=True)
                rows.extend((advance(), advance()))
                after = sample(admin.admin, include_attempts=True)
                rows.extend((advance(), advance()))
            final = sample(admin.admin, include_attempts=True)
    except (PyMongoError, OSError, ValueError, Violation):
        raise Violation("authenticated monitoring fixture incomplete") from None
    return {"calls": rows, "beforeOperation": delta(baseline, before),
            "operation": delta(before, after), "afterOperation": delta(after, final)}
