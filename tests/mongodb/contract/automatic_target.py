"""Local no-encryption-required fixture with actual C calls and MongoDB readback."""

from pathlib import Path
import os
import select
import tempfile
import socketserver
import subprocess
import threading
import time
from types import SimpleNamespace

from ports import available_port
import bsoncodec
import deadline_samples
import driver
import loss
import oidc_human_target as framing
import oidc_target
import vault_build
import wire
from mongo80 import automatic_batches as model, auxiliary_process, key_vault, oidc
from mongo80.terms import Violation, same_pattern


def identifiers(rows, req):
    if (type(rows) is not list or len(rows) > req["count"]
            or any(type(row) is not dict or set(row) != {"_id", "padding"}
                   or type(row["_id"]) is not int or not 0 <= row["_id"] < req["count"]
                   or row["padding"] != "x" * req["padding"] for row in rows)):
        raise Violation("unexpected test document or padding")
    return [row["_id"] for row in rows]


def write(command, req, *, persisted=False):
    bulk = req["api"] == model.BULK
    db = "admin" if bulk else "batches"
    name = "bulkWrite" if bulk else "insert"
    if ((not persisted and next(iter(command), None) != name)
            or command.get("$db") != db or command.get("ordered") is not True
            or command.get(name) != (1 if bulk else "docs")):
        raise Violation("unexpected ordered write")
    def check_rows(rows):
        if not persisted:
            return identifiers(rows, req)
        if (type(rows) is not list or not rows or len(rows) > req["count"]
                or any(type(row) is not dict or set(row) != {"_id"} or type(row["_id"]) is not int
                       or not 0 <= row["_id"] < req["count"] for row in rows)):
            raise Violation("invalid event identifiers")
        return [row["_id"] for row in rows]

    if not bulk:
        return check_rows(command.get("documents"))
    if (command.get("nsInfo") != [{"ns": "batches.docs"}] or command.get("errorsOnly") is not True
            or type(command.get("ops")) is not list or any(type(op) is not dict
            or set(op) != {"insert", "document"} or type(op["insert"]) is not int
            or op["insert"] != 0 for op in command["ops"])):
        raise Violation("unexpected bulk insert or namespace")
    return check_rows([op["document"] for op in command["ops"]])


class Analysis(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(6)
        self.server.connections += 1
        self.server.arrivals.append(time.monotonic_ns())
        case = self.server.req.get("processCase")
        if case in ("down", "bypass-down") or case == "retry" and self.server.connections == 1:
            if not loss.frame(self.request):
                raise Violation("expected selection greeting before closure")
            return
        for i in range(16):
            raw = loss.frame(self.request)
            if not raw:
                return
            doc, legacy = framing.request(raw)
            if next(iter(doc), "").lower() in ("hello", "ismaster"):
                answer = oidc.GREETING
            else:
                if (doc.get("jsonSchema") != {"bsonType": "object"} or doc.get("isRemoteSchema") is not False
                        or set(doc) - {"insert", "ordered", "lsid", "documents", "jsonSchema", "isRemoteSchema",
                                       "$db", "bulkWrite", "errorsOnly", "nsInfo", "ops", "$clusterTime"}):
                    raise Violation("expected only the local object schema")
                ids = write(doc, self.server.req)
                if not ids:
                    raise Violation("empty analysis request")
                self.server.groups.append(ids)
                answer = {"ok": 1, "schemaRequiresEncryption": False, "hasEncryptedPlaceholders": False}
            self.request.sendall(wire.answer(raw, i + 1, answer, greeting=legacy))
        raise Violation("too many analysis requests")


class Peer(socketserver.TCPServer):
    def handle_error(self, request, client_address):
        self.failed = True


def projected(event, req):
    command = dict(event["command"])
    write(command, req)
    for key in ("lsid", "$clusterTime"):
        command.pop(key, None)
    if req["api"] == model.BULK:
        for op in command["ops"]:
            del op["document"]["padding"]
    else:
        for row in command["documents"]:
            del row["padding"]
    return {**event, "command": command}


def warnings(stderr):
    messages = [line.lower() for line in stderr.splitlines() if line.startswith(b"WARNING ")]
    return {"schemaWarning": any(b"schema" in line for line in messages),
            "libraryWarning": any(b"crypt_shared" in line for line in messages)}


def receipts(reader):
    """The child and parent close their copies of the pipe before EOF."""
    data = bytearray()
    while True:
        if len(data) > 4096 or not select.select([reader], [], [], 3)[0]:
            raise Violation("invalid or incomplete analysis process receipts")
        part = reader.read(4096)
        if not part:
            break
        data.extend(part)
    stream = bsoncodec.Reader(bytes(data))
    children = []
    while stream.pos < stream.end:
        children.append(stream.document())
    return children


def invoke(binary, uri, data, observe_child):
    if not observe_child:
        return subprocess.run([binary, uri], env=driver.adapter_env(binary), input=data,
                              capture_output=True, timeout=18), []
    with tempfile.TemporaryDirectory() as cwd:
        binary = Path(binary).resolve(strict=True)
        (Path(cwd) / "mongocryptd").symlink_to(binary)
        read_fd, write_fd = os.pipe()
        with os.fdopen(read_fd, "rb", buffering=0) as reader:
            try:
                env = {**driver.adapter_env(binary), "SPEC_ANALYSIS_PIPE": str(write_fd)}
                proc = subprocess.run([binary, uri], env=env, cwd=cwd, input=data, pass_fds=(write_fd,),
                                      capture_output=True, timeout=18)
            finally:
                os.close(write_fd)
            return proc, receipts(reader)


def observe(binary, port, plan):
    if (Path(binary).name != vault_build.ADAPTER
            or not any(same_pattern(plan, p) for p in (*model.histories(), *auxiliary_process.histories()))):
        raise ValueError("unregistered automatic batch")
    req = plan.steps[0].request
    uri = f"mongodb://127.0.0.1:{port}/?directConnection=true&retryWrites=false"
    with Peer(("127.0.0.1", available_port()), Analysis) as server:
        server.groups, server.req, server.failed, server.connections = [], req, False, 0
        server.arrivals = []
        thread = threading.Thread(target=server.serve_forever, args=(0.03,), daemon=True)
        thread.start()
        try:
            data = bsoncodec.encode({**req, "analysisPort": server.server_address[1]})
            proc, children = invoke(binary, uri, data, "processCase" in req)
        except subprocess.TimeoutExpired as error:
            raise Violation("automatic batch timeout") from error
        finally:
            server.shutdown()
            thread.join()
    if proc.returncode or server.failed:
        raise Violation("automatic batch client or local analysis failed")
    raw, = driver.decode_results(proc.stdout, 1)
    with wire.connect(port) as connection:
        reply = oidc_target.command(connection, {"find": "docs", "filter": {}, "sort": {"_id": 1}, "$db": "batches"})
    if reply.get("ok") != 1 or reply.get("cursor", {}).get("id") != 0:
        raise Violation("incomplete automatic batch readback")
    stored = identifiers(reply["cursor"]["firstBatch"], req)
    process = {}
    if "processCase" in req:
        process = {"children": children, "connections": server.connections,
                   "invalidArgs": raw.get("invalidArgs", False), "libraryRequired": raw.get("libraryRequired", False),
                   "selectionError": raw.get("selectionError", False)}
        if req["processCase"] == "retry":
            gap = server.arrivals[1] - server.arrivals[0] if server.connections >= 2 else None
            process.update(retryNS=gap, withinBudget=gap is not None and gap < 2_500_000_000)
    return {"enabled": raw["enabled"], "success": raw["success"], "inserted": raw.get("inserted", 0),
            "tooLarge": raw.get("diagnostic") == ("unable to send document at index 0. "
                                                  "Sending would exceed maxMessageSizeBytes=2097152"),
            "events": [projected(e, req) for e in raw["events"]], "analysis": server.groups,
            "stored": stored, **warnings(proc.stderr), **process}


def validate(step, sample, compared):
    flags = ("enabled", "success", "tooLarge", "schemaWarning", "libraryWarning")
    req = step.request
    process = set()
    if "processCase" in req:
        flags += ("invalidArgs", "libraryRequired", "selectionError")
        process = {"children", "connections"}
        if (type(sample) is not dict or type(sample.get("children")) is not list
                or type(sample.get("connections")) is not int or sample["connections"] < 0):
            raise ValueError("invalid analysis process sample")
        if req["processCase"] == "retry":
            process.update(("withinBudget", "retryNS"))
            gap = sample.get("retryNS")
            if ("retryNS" not in sample or (gap is None) != (sample["connections"] < 2)
                    or gap is not None and (type(gap) is not int or gap < 0)
                    or sample.get("withinBudget") is not (gap is not None and gap < 2_500_000_000)):
                raise ValueError("invalid analysis retry interval")
        for child in sample["children"]:
            if (type(child) is not dict or set(child) != {"args", "redirected"} or type(child["args"]) is not list
                    or any(type(arg) is not str for arg in child["args"]) or type(child["redirected"]) is not bool):
                raise ValueError("invalid analysis process arguments")
    if (type(sample) is not dict or set(sample) != {*flags, *process, "inserted", "events", "analysis", "stored"}
            or any(type(sample[k]) is not bool for k in flags)
            or type(sample["inserted"]) is not int or not 0 <= sample["inserted"] <= req["count"]
            or any(type(sample[k]) is not list for k in ("events", "analysis", "stored"))
            or any(type(group) is not list or len(group) > req["count"]
                   or any(type(i) is not int or not 0 <= i < req["count"] for i in group)
                   for group in [*sample["analysis"], sample["stored"]])):
        raise ValueError("invalid automatic batch sample")
    for event in sample["events"]:
        if type(event) is not dict or set(event) != {"name", "database", "command"}:
            raise ValueError("invalid automatic batch event")
        doc = event["command"]
        if (type(doc) is not dict or event["name"] != step.command
                or event["database"] != doc.get("$db")):
            raise ValueError("invalid event namespace")
        try:
            write(doc, req, persisted=True)
        except Violation as error:
            raise ValueError("invalid event payload") from error


def summarize(records, tasks, observed, published):
    plans = [SimpleNamespace(name=p.name, steps=p.steps, suite=model.SUITE)
             for p in tasks if type(p) is key_vault.Program and p.steps[0].request.get("automaticBatch") is True]
    result = deadline_samples.compare(records, plans, observed, published, model.SUITE, validate)
    if len(records) != len(plans):
        raise ValueError("incomplete automatic batch observations")
    return result
