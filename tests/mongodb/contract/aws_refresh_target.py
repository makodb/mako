"""Read two authorizations in one C process before and after an environment change."""

import subprocess
import threading

from ports import available_port
import aws_target as aws
import bsoncodec
import deadline_samples
import driver
from mongo80.terms import Violation, same_pattern
from mongo80 import aws_conversation as login, aws_refresh as model


def observe(port, plan, adapter):
    if type(port) is not int or not 0 < port <= 65535 or not any(same_pattern(plan, p) for p in model.histories()):
        raise ValueError("registered refresh observation required")
    case = plan.steps[0].request["rotation"]
    environment = "temporary" if case == "remove" else "ordinary"
    env = aws.environment(driver.adapter_env(adapter), environment)
    mode = "remove" if case == "remove" else "add"
    with aws.Peer(("127.0.0.1", available_port()), aws.Handler) as local:
        local.case, local.port, local.rotation, local.samples, local.failed = case, port, True, [], False
        uri = (f"mongodb://127.0.0.1:{local.server_address[1]}/?authMechanism=MONGODB-AWS"
               "&directConnection=true&retryReads=false&serverSelectionTimeoutMS=2400&socketTimeoutMS=3000")
        calls = [login.REQUEST, {"api": "mongoc_client_new", "clientSlot": 1},
                 {**login.REQUEST, "clientSlot": 1, "refreshFixture": mode}]
        thread = threading.Thread(target=local.serve_forever, args=(0.025,), daemon=True)
        thread.start()
        try:
            proc = subprocess.run([adapter, uri], env=env, input=b"".join(map(bsoncodec.encode, calls)),
                                  capture_output=True, timeout=13)
        except subprocess.TimeoutExpired:
            raise Violation("AWS refresh deadline") from None
        finally:
            local.shutdown()
            thread.join()
    if proc.returncode or local.failed or len(local.samples) != 2:
        raise Violation("AWS refresh helper unfinished")
    first, new, second = driver.decode_results(proc.stdout, 3)
    if new.get("success") is not True or new.get("events"):
        raise Violation("expected silent construction of a second client")
    for item, raw in zip(local.samples, (first, second), strict=True):
        item.update(success=raw["success"], errorCode=raw.get("error", {}).get("code"),
                    authError=raw.get("error", {}).get("clientAuthenticate", False),
                    events=[e["name"] for e in raw["events"]])
    return {"sessions": local.samples, "hidden": aws.hidden(proc.stdout) and aws.hidden(proc.stderr)}


def validate(step, sample, compared):
    if (compared or type(sample) is not dict or set(sample) != {"sessions", "hidden"}
            or type(sample["hidden"]) is not bool
            or type(sample["sessions"]) is not list or len(sample["sessions"]) != 2):
        raise ValueError("wrong AWS refresh receipt")
    for i, session in enumerate(sample["sessions"]):
        if type(session) is not dict or "errorCode" not in session:
            raise ValueError("missing AWS session result")
        fields = dict(session)
        code = fields.pop("errorCode")
        aws.validate(step, fields, False, refreshed=i == 1 and fields.get("source") == "updated")
        if code is not None and type(code) is not int or (code is None) != fields["success"]:
            raise ValueError("inconsistent AWS return code")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete AWS refresh observations")
    return result
