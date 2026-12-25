"""Check an individual C client ping on a fresh private status responder and TLS server."""

from contextlib import contextmanager
from pathlib import Path
import subprocess
import time
from urllib.parse import quote

from mongo80 import ocsp_prose as model
from mongo80.terms import Violation
import ocsp_fixture


def uri(port, plan, trust):
    if (not model.registered(plan) or type(port) is not int or not 0 < port < 65536 or trust is None or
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
    if target != "mongodb" or len(plans) != 1 or not model.registered(plans[0]):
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


def observe(deployment, plan, binary):
    import driver
    if not model.registered(plan) or deployment.profile != plan.profile or deployment.target != "mongodb":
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
    result, = driver.invoke(binary, deployment.port, plan, trust=root / "ca.pem")
    if responder.failed:
        raise Violation("status request did not match the fixture")
    result.update(stapledStatus=status, statusServed=responder.requests > before)
    return result
