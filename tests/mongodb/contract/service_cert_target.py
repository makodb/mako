"""Connect only to an owned balancer. Use the requested name solely for TLS identity checks."""

from dataclasses import replace
import socket
import ssl
from urllib.parse import quote

from mongo80 import service_certificates as model
from mongo80.terms import ObjectId, same_pattern, Violation
import deadline_samples
import driver
import wire


def native(port, deployment, plan, adapter):
    step, = plan.steps
    req = step.request
    host = req["host"]
    if host not in ("localhost", "127.0.0.1"):
        raise ValueError("a native client needs a loopback host")
    uri = (f"mongodb://{host}:{port}/?loadBalanced=true&tls=true&tlsCAFile="
           + quote(str(deployment.trust), safe="") + "&serverSelectionTimeoutMS=5000&connectTimeoutMS=5000")
    ping = {k: req[k] for k in ("api", "database", "command")}
    batch = replace(plan, steps=(replace(step, command="ping", request=ping),))
    messages = list(driver.inputs(batch))
    with driver._live_calls(adapter, uri, batch, messages.__getitem__) as advance:
        response = advance()
    return (response.get("success") is True and response.get("reply", {}).get("ok") == 1
            and [event["name"] for event in response["events"]] == ["ping"])


def observe(deployment, plan, adapter):
    if (not any(same_pattern(plan, p) for p in model.histories())
            or deployment.profile != plan.profile or deployment.target != "mongodb"
            or deployment.trust != deployment.data / "transport" / "ca.pem"):
        raise ValueError("registered private TLS service case required")
    req = plan.steps[0].request
    port = deployment.balanced["multiple"]
    if type(port) is not int or not 0 < port < 65536:
        raise ValueError("missing private distributor")
    context = ssl.create_default_context(cafile=deployment.trust)
    results, services, known = [], [], {}
    greetings = 0
    for number in range(1, req["connections"] + 1):
        with socket.create_connection(("127.0.0.1", port), timeout=6) as raw:
            try:
                tls = context.wrap_socket(raw, server_hostname=req["host"])
            except ssl.SSLCertVerificationError as exc:
                message = exc.verify_message.lower()
                mismatch = "hostname mismatch" in message or "ip address mismatch" in message
                results.append("mismatch" if mismatch else "untrusted")
                continue
            with tls:
                results.append("valid")
                tls.sendall(wire.frame(number, req["hello"]))
                greetings += 1
                reply = wire.receive(tls, number)
                service = reply.get("serviceId")
                if reply.get("ok") != 1 or reply.get("msg") != "isdbgrid" or type(service) is not ObjectId:
                    raise Violation("verified TLS service did not supply a router identifier")
                services.append(known.setdefault(service, len(known)))
    clients = [native(port, deployment, plan, adapter) for _ in range(2)] if "api" in req else []
    return {"verification": results, "greetings": greetings, "services": services, "native": clients}


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != {"verification", "greetings", "services", "native"}
            or any(type(sample[k]) is not list for k in ("verification", "services", "native"))
            or len(sample["verification"]) != step.request["connections"]
            or any(s not in ("valid", "untrusted", "mismatch") for s in sample["verification"])
            or type(sample["greetings"]) is not int or sample["greetings"] != len(sample["services"])
            or sample["greetings"] != sample["verification"].count("valid")
            or any(type(i) is not int or i < 0 or i > n for n, i in enumerate(sample["services"]))
            or any(type(v) is not bool for v in sample["native"])
            or len(sample["native"]) != (2 if "api" in step.request else 0)):
        raise ValueError("invalid service identity check")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete service identity run")
    return result
