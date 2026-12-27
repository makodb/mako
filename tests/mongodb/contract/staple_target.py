"""Local TLS status fixture for signed responses which a mongod may decline to staple."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import datetime, timezone
import socket
import ssl
import struct
import subprocess
import time

from mongo80 import ocsp_staples as model
import deadline_samples
from mongo80.terms import Violation
import driver
import loss
import ocsp_fixture
import targets
import wire


def forward(process, port, root):
    """Pass only this test's handshake and ping traffic to the MongoDB TLS listener."""
    context = ssl.create_default_context(cafile=root / "ca.pem")
    commands = []
    with socket.create_connection(("127.0.0.1", port), timeout=8) as sock:
        with context.wrap_socket(sock, server_hostname="127.0.0.1") as server:
            while header := process.stdout.read(4):
                length, = struct.unpack("<i", header)
                if not 16 <= length <= wire.MAX_FRAME:
                    raise Violation("invalid length in the certificate status fixture")
                packet = header + process.stdout.read(length - 4)
                if len(packet) != length:
                    raise Violation("incomplete status fixture packet")
                command = loss.command(packet)
                if command not in (None, "hello", "isMaster", "ismaster", "ping", "endSessions"):
                    raise Violation("unexpected status fixture command")
                commands.append(command or "hello")
                server.sendall(packet)
                process.stdin.write(loss.frame(server))
                process.stdin.flush()
    return commands


@contextmanager
def listener(root, serial):
    port = targets.available_port()
    args = ["openssl", "s_server", "-accept", f"127.0.0.1:{port}", "-quiet", "-naccept", "2",
            "-cert", "leaf.pem", "-key", "server.pem", "-status_file", "response.der"]
    with subprocess.Popen(args, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 3
            while True:
                try:
                    status = ocsp_fixture.probe(root, port, serial)
                    break
                except subprocess.CalledProcessError as error:
                    if proc.poll() is not None or time.monotonic() >= deadline or b"Connection refused" not in error.stderr:
                        raise Violation("could not confirm the local status attachment") from error
                    time.sleep(.025)
            if status != "good":
                raise Violation("expected an attached status")
            yield proc, port
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    proc.kill()


def execute(root, server_port, serial, binary, plan):
    with ThreadPoolExecutor(max_workers=1) as worker, listener(root, serial) as (proc, port):
        task = worker.submit(forward, proc, server_port, root)
        result, = driver.invoke(binary, port, plan, trust=root / "ca.pem")
        commands = task.result(timeout=5)
        if proc.wait(timeout=2) != 0:
            raise Violation("local TLS fixture did not exit cleanly")
    return result, commands


def observe(deployment, plan, binary):
    from cryptography.x509.ocsp import load_der_ocsp_response
    if not model.registered(plan) or deployment.profile != plan.profile or deployment.target != "mongodb":
        raise ValueError("expected a registered private TLS fixture")
    responder = deployment.ocsp
    status = load_der_ocsp_response(responder.response)
    before = responder.requests
    start = datetime.now(timezone.utc).replace(tzinfo=None)
    interval = (status.this_update, status.next_update)
    root = deployment.data / "transport"
    result, commands = execute(root, deployment.port, status.serial_number, binary, plan)
    end = datetime.now(timezone.utc).replace(tzinfo=None)
    window = model.validity(*interval, start)
    if window != model.validity(*interval, end) or responder.failed:
        raise Violation("unreliable certificate status observation")
    err = result.get("error", {})
    return {"sameCertificate": status.serial_number == responder.serial, "window": window,
            "success": result["success"], "selectionFailure": err.get("selectionFailure", False),
            "statusError": "Failed OCSP verification" in err.get("message", ""),
            "acknowledged": result.get("reply", {}).get("ok") == 1,
            "statusRequests": responder.requests - before, "events": [row["name"] for row in result["events"]],
            "greetings": sum(name.lower() in ("hello", "ismaster") for name in commands),
            "pings": commands.count("ping")}


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != set(step.expect)
            or sample["window"] not in ("current", "expired", "future")
            or any(type(sample[key]) is not bool for key in (
                "sameCertificate", "success", "selectionFailure", "statusError", "acknowledged"))
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("greetings", "pings", "statusRequests"))
            or type(sample["events"]) is not list or any(type(name) is not str for name in sample["events"])):
        raise ValueError("invalid status attachment observation")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete status attachment run")
    return result
