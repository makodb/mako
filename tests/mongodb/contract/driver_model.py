"""Run one pinned C driver against a closed, precompiled protocol script."""

from datetime import datetime, timezone
import select
import socket
import socketserver
import struct
import tempfile
import threading
import time

import bsoncodec
import client_frames
import contract
import driver
import loss
from mongo80 import client_batches as model
from mongo80.terms import Contains, Violation, check
import run as deployments
import targets


def reply(request, sequence, document, *, greeting=False):
    ident, = struct.unpack_from("<i", request, 4)
    if greeting:
        opcode, body = 1, struct.pack("<iqii", 0, 0, 0, 1)
    else:
        opcode, body = 2013, bytes(5)
    payload = body + bsoncodec.encode(document)
    return struct.pack("<iiii", 16 + len(payload), sequence, ident, opcode) + payload


def verify_batch(message, event, limits):
    if len(message) > limits["maxMessageSizeBytes"]:
        raise Violation("insert exceeds advertised message limit")
    reader = bsoncodec.Reader(message)
    size, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if size != len(message) or previous or opcode != 2013 or flags:
        raise Violation("invalid acknowledged OP_MSG header")
    body = sequence = None
    while reader.pos < reader.end:
        kind = reader.number("B")
        if kind == 0 and body is None:
            body = reader.document()
        elif kind == 1 and sequence is None:
            length = reader.number("i")
            sequence = bsoncodec.Reader(reader.take(length - 4))
        else:
            raise Violation("expected one body and one sequence")
    if not body or next(iter(body)) != "insert" or sequence is None:
        raise Violation("missing insert body or documents sequence")
    if sequence.cstring("sequence") != "documents":
        raise Violation("wrong sequence name")
    expected = event["command"]
    fields = {k: v for k, v in expected.fields.items() if k != "documents"}
    fields["$db"] = event["database"]
    check(Contains(fields, ("documents", *expected.absent)), body, {}, "insert")
    documents = expected.fields["documents"]
    if not 0 < len(documents) <= limits["maxWriteBatchSize"]:
        raise Violation("batch outside advertised count")
    for index, row in enumerate(documents):
        encoded = bsoncodec.encode(row)
        if len(encoded) > limits["maxBsonObjectSize"] or sequence.take(len(encoded)) != encoded:
            raise Violation(f"wrong document bytes at index {index}")
    if sequence.pos != sequence.end:
        raise Violation("unexpected documents after batch")


class Peer(socketserver.BaseRequestHandler):
    """Synchronous, single-client server. It has no connection to a database."""

    def handle(self):
        peer = self.server
        peer.connections += 1
        self.request.settimeout(10)
        try:
            if peer.connections != 1:
                raise Violation("unexpected reconnect")
            first = loss.frame(self.request)
            if not first:
                raise Violation("missing handshake")
            check(model.GREETING, client_frames.greeting(first), {}, "greeting")
            self.request.sendall(reply(first, 1, peer.limits, greeting=True))
            for number, (event, result) in enumerate(peer.script, 2):
                message = loss.frame(self.request)
                if message is None:
                    raise Violation(f"missing insert batch {number - 1}")
                verify_batch(message, event, peer.limits)
                peer.received += 1
                self.request.sendall(reply(message, number, result))
            extra = loss.frame(self.request)
            if extra is not None:
                name = loss.command(extra)
                raise Violation(f"unexpected {name} after permitted batch {peer.received}")
        except (OSError, Violation, ValueError) as error:
            peer.errors.append(str(error))


def exercise(binary, case, plan, replies):
    step, = plan.steps
    events = step.expect.fields["events"]
    with socketserver.TCPServer(("127.0.0.1", 0), Peer) as peer:
        peer.script = list(zip(events, replies, strict=True))
        peer.limits = case.hello()
        peer.errors = []
        peer.connections = peer.received = 0
        server = threading.Thread(target=peer.serve_forever, args=(0.01,))
        server.start()
        try:
            observation, = driver.invoke(binary, peer.server_address[1], plan)
        finally:
            peer.shutdown()
            server.join()
    if peer.errors:
        raise Violation(peer.errors[0])
    if peer.connections != 1 or peer.received != len(events):
        raise Violation("incomplete driver conversation")
    check(step.expect, observation, {}, "insert_many")
    return peer.received


def local_plans():
    # No application commands alone does not imply no network activity.
    # Server discovery and session creation can issue a handshake.
    plans = []
    for plan in contract.compile_plans("driver-settings"):
        if (plan.profile == "standalone" and all(
                "settingsSlot" in step.request and step.command is None
                and step.expect.fields["events"] == [] for step in plan.steps)):
            plans.append(plan)
    return plans


def exercise_local(binary, plan):
    if plan not in local_plans():
        raise ValueError("expected a registered local settings plan")
    # No accept or reply. An attempted connection stays visible to select
    # even if the driver closes its socket before returning.
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        try:
            values = driver.invoke(binary, listener.getsockname()[1], plan)
        finally:
            if select.select([listener], [], [], 0)[0]:
                raise Violation("local driver call attempted to connect")
    bindings = {}
    for index, (step, value) in enumerate(zip(plan.steps, values, strict=True), 1):
        check(step.expect, value, bindings, f"{step.request['api']}[{index}]")


def run(args):
    start = time.monotonic()
    version, harness = contract.contract_id(), contract.harness_id()
    contract.compile_plans("all")
    if args.suite == "local":
        compiled = [(None, p, ()) for p in local_plans() if not args.case or p.name == args.case]
    else:
        compiled = [(c, *c.compile()) for c in model.CASES if not args.case or c.name == args.case]
    if not compiled:
        raise ValueError("unknown driver-model case")
    reviews = contract.mandatory_reviews([plan for _, plan, _ in compiled], contract.rulebook())
    report = {"target": "driver-model", "suite": args.suite, "specSHA256": version,
              "harnessSHA256": harness, "timeUTC": datetime.now(timezone.utc).isoformat(),
              "mandatoryReviews": reviews, "cases": {}, "failures": []}
    with tempfile.TemporaryDirectory() as directory:
        binary = driver.compile_adapter(directory, args.offline)
        report["driverSHA256"] = targets.binary_id(binary)
        for case, plan, replies in compiled:
            rules = sorted({r for step in plan.steps for r in step.rules})
            try:
                if case is None:
                    exercise_local(binary, plan)
                    result = {"calls": len(plan.steps)}
                else:
                    result = {"batches": exercise(binary, case, plan, replies), "inputs": case.count}
                report["cases"][plan.name] = {**result, "rules": rules}
                print(plan.name, "passed,", ", ".join(f"{k}={v}" for k, v in result.items()))
            except (Violation, OSError, ValueError) as error:
                report["failures"].append({"case": plan.name, "rules": rules, "reason": str(error)[:256]})
                print(f"{plan.name} failed, {str(error)[:256]}")
    if (version, harness) != (contract.contract_id(), contract.harness_id()):
        raise RuntimeError("specification or harness changed during the driver-model run")
    report["secondsIncludingStartup"] = round(time.monotonic() - start, 3)
    report["verdict"] = "failed" if report["failures"] else "source-review" if reviews else "passed"
    print(f"driver-model {len(report['cases'])}/{len(compiled)} cases, {report['verdict']}")
    for key in sorted(reviews):
        print(f"Mandatory driver rule {key} remains under source review.")
    deployments.record(report)
    if report["failures"] or reviews:
        raise SystemExit(1 if report["failures"] else 3)
