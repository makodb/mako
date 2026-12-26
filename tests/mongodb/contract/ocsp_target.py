"""Check an individual C client ping on a fresh private status responder and TLS server."""

from contextlib import contextmanager
from pathlib import Path
import subprocess
import time
from urllib.parse import quote

from mongo80 import ocsp_paths, ocsp_prose as model, ocsp_staples
from mongo80.terms import Violation
import ocsp_fixture


def registered(plan):
    return model.registered(plan) or ocsp_paths.registered(plan) or ocsp_staples.registered(plan)


def uri(port, plan, trust):
    if (not registered(plan) or type(port) is not int or not 0 < port < 65536 or trust is None or
            Path(trust).name != "ca.pem" or Path(trust).parent.name != "transport"):
        raise ValueError("registered OCSP deployment required")
    mode = plan.steps[0].request["ocspFixture"]["mode"]
    suffix = "" if mode == "default" else "&" + mode + "=true"
    return (f"mongodb://127.0.0.1:{port}/?directConnection=true&tls=true&tlsCAFile="
            + quote(str(trust), safe="") + suffix
            + "&retryReads=false&serverSelectionTimeoutMS=2500&connectTimeoutMS=2500&socketTimeoutMS=4000")


@contextmanager
def deployment(target, binary, root, plans):
    import targets
    if target != "mongodb" or len(plans) != 1 or not registered(plans[0]):
        raise ValueError("one isolated OCSP profile required")
    plan, = plans
    fixture = plan.steps[0].request["ocspFixture"]
    try:
        with ocsp_fixture.responder(root / "transport", fixture) as responder:
            with targets.Deployment(target, binary, root, plan.profile) as member:
                member.ocsp = responder
                yield member
    except (OSError, subprocess.SubprocessError) as error:
        raise targets.StartupError.readiness("OCSP fixture unavailable", error) from error


def ping_result(row):
    """Keep the ping verdict, command name and status flags, omitting session IDs and endpoint details."""
    result = {"success": row["success"], "events": [
        {"name": event["name"], "database": event["database"],
         "command": {"ping": event["command"].get("ping")}} for event in row["events"]]}
    if "error" in row:
        result["error"] = {key: row["error"].get(key) for key in ("selectionFailure", "revoked", "requiredStaple")}
    if "reply" in row:
        result["reply"] = {"ok": row["reply"].get("ok")}
    return result


def observe(deployment, plan, binary):
    import driver
    if not registered(plan) or deployment.profile != plan.profile or deployment.target != "mongodb":
        raise ValueError("unexpected OCSP observer")
    root = deployment.data / "transport"
    responder = deployment.ocsp
    deadline = time.monotonic() + 8
    try:
        while True:
            status = ocsp_fixture.probe(root, deployment.port, responder.serial)
            if status or plan.profile != model.STAPLED or time.monotonic() >= deadline:
                break
            time.sleep(0.05)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        raise Violation("could not establish the server's certificate status") from error
    before = responder.requests
    crl, intermediate = responder.crl, responder.intermediate
    rows = driver.invoke(binary, deployment.port, plan, trust=root / "ca.pem")
    if responder.failed:
        raise Violation("status request did not match the fixture")
    if plan.suite == ocsp_paths.SUITE:
        first, created, second = rows
        return {"pings": [ping_result(first), ping_result(second)], "created": created["success"],
                "stapledStatus": status,
                "statusRequests": responder.requests - before,
                "crlRequests": responder.crl - crl, "intermediateRequests": responder.intermediate - intermediate}
    result, = rows
    result.update(stapledStatus=status, statusServed=responder.requests > before)
    return result


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != set(step.expect)
            or type(sample["created"]) is not bool or sample["stapledStatus"] not in (None, "good", "revoked")
            or any(type(sample[k]) is not int or sample[k] < 0
                   for k in ("statusRequests", "crlRequests", "intermediateRequests"))
            or type(sample["pings"]) is not list or len(sample["pings"]) != 2
            or any(type(p) is not dict or type(p.get("success")) is not bool
                   or type(p.get("events")) is not list for p in sample["pings"])):
        raise ValueError("invalid status observation")


def summarize(records, tasks, observed):
    import deadline_samples
    result = deadline_samples.compare(records, tasks, observed, [], ocsp_paths.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == ocsp_paths.SUITE for p in tasks):
        raise ValueError("incomplete status observations")
    return result
