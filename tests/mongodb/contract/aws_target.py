"""An isolated AWS conversation. Always supply fixture values in a fresh C process.

Only the fixed find reaches MongoDB. The peer never forwards the
authentication exchange. No AWS service or user credential is involved.
"""

import os
import re
import socketserver
import subprocess
import threading

from ports import available_port
import bsoncodec
import deadline_samples
import driver
import loss
import oidc_human_target as framing
import oidc_target
import wire
from mongo80 import aws_conversation as model, oidc
from mongo80.terms import Binary, Violation, same_pattern


KEY = "fixtureEnvironment"
URI_KEY = "fixtureURI"
UPDATED = "fixtureReplacement"
DUMMY = "contractFixtureOnly"
URI_DUMMY = "contractUriFixtureOnly"
SESSION = "contractTemporaryFixture"


def environment(base, case):
    if case not in model.CASES:
        raise ValueError("unknown AWS test")
    env = {k: v for k, v in base.items() if not k.startswith(("AWS_", "MONGODB_"))}
    env.update(AWS_EC2_METADATA_DISABLED="true", AWS_CONFIG_FILE="/dev/null",
               AWS_SHARED_CREDENTIALS_FILE="/dev/null", HOME="/nonexistent")
    if case != "session-only":
        env["AWS_ACCESS_KEY_ID"] = KEY
    if case not in ("incomplete", "session-only"):
        env["AWS_SECRET_ACCESS_KEY"] = DUMMY
    if case in ("temporary", "session-only"):
        env["AWS_SESSION_TOKEN"] = SESSION
    return env


def contents(doc):
    blob = doc.get("payload")
    if (doc.get("$db") != "$external" or type(blob) is not Binary or blob.subtype != 0):
        raise Violation("expected external SASL document")
    reader = bsoncodec.Reader(blob.data)
    fields = reader.document()
    if reader.pos != reader.end:
        raise Violation("trailing SASL payload data")
    return fields


def first(doc):
    fields = contents(doc)
    nonce = fields.get("r")
    if (doc.get("mechanism") != "MONGODB-AWS" or doc.get("saslStart") != 1
            or set(fields) != {"r", "p"} or type(fields["p"]) is not int or fields["p"] != 110
            or type(nonce) is not Binary or nonce.subtype != 0 or len(nonce.data) != 32):
        raise Violation("wrong AWS initial shape")
    return nonce.data


def summary(doc):
    fields = contents(doc)
    if (doc.get("conversationId") != 1 or doc.get("saslContinue") != 1
            or set(fields) not in ({"a", "d"}, {"a", "d", "t"})
            or not re.fullmatch(r"[0-9]{8}T[0-9]{6}Z", fields.get("d", ""))
            or ("t" in fields and fields["t"] != SESSION)):
        raise Violation("wrong AWS continuation shape")
    # Inspect only the public scope fields. Do not retain the authorization value.
    scope = re.match(r"AWS4-HMAC-SHA256 Credential=([^/]+)/([0-9]{8})/([^/]+)/sts/aws4_request,", fields["a"])
    if (not scope or scope[1] not in (KEY, URI_KEY, UPDATED) or scope[2] != fields["d"][:8]
            or not re.fullmatch(r"[a-z0-9-]{1,63}", scope[3])):
        raise Violation("wrong fixture identity, service or time")
    return {"source": {URI_KEY: "uri", KEY: "environment", UPDATED: "updated"}[scope[1]],
            "region": scope[3], "temporary": "t" in fields, "final": True}


def hidden(raw):
    return all(tag.encode() not in raw for tag in (DUMMY, URI_DUMMY))


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(5)
        server = self.server
        case = server.case
        if getattr(server, "rotation", False):
            if len(server.samples) >= 2:
                raise Violation("extra authorization attempt")
            state = initial()
            server.samples.append(state)
        else:
            state = server.state
        for i in range(5):
            raw = loss.frame(self.request)
            if not raw:
                return
            state["hidden"] &= hidden(raw)
            doc, legacy = framing.request(raw)
            name = next(iter(doc))
            if name.lower() in ("hello", "ismaster"):
                name = "hello"
                response = oidc.GREETING
            elif name == "saslStart":
                prefix = first(doc)
                state["first"] = True
                nonce = prefix + os.urandom(32)
                if case == "nonce-short":
                    nonce = nonce[:-1]
                if case == "nonce-long":
                    nonce += b"x"
                if case == "nonce-mismatch":
                    nonce = bytes([prefix[0] ^ 1]) + nonce[1:]
                reply = {"s": Binary(nonce), "h": model.HOSTS.get(case, model.STANDARD)}
                response = {"ok": 1, "conversationId": 1, "done": False, "payload": Binary(bsoncodec.encode(reply))}
            elif name == "saslContinue":
                state.update(summary(doc))
                response = oidc.SASL
                if case == "denied" and len(server.samples) == 1:
                    response = {"ok": 0, "code": 18, "errmsg": "authentication failed"}
            elif name == "find" and state["final"] and doc.get("find") == "docs" and doc.get("filter") == {}:
                with wire.connect(server.port) as conn:
                    response = oidc_target.command(conn, {"find": "docs", "filter": {}, "$db": "aws_test"})
                if response.get("ok") != 1:
                    raise Violation("application fixture unavailable")
            else:
                raise Violation("unexpected AWS conversation stage")
            state["wire"].append(name)
            self.request.sendall(wire.answer(raw, i + 1, response, greeting=legacy))
            if name == "find" or response.get("code") == 18:
                return
        raise Violation("AWS conversation exceeded fixture length")


class Peer(socketserver.TCPServer):
    def handle_error(self, request, client_address):
        self.failed = True


def initial():
    return {"wire": [], "first": False, "final": False, "source": "none", "region": None,
            "temporary": False, "hidden": True}


def observe(port, plan, adapter):
    if type(port) is not int or not 0 < port <= 65535 or not any(same_pattern(plan, p) for p in model.histories()):
        raise ValueError("registered AWS test required")
    case = plan.steps[0].request["example"]
    state = initial()
    with Peer(("127.0.0.1", available_port()), Handler) as local:
        local.case, local.port, local.state, local.failed = case, port, state, False
        prefix = URI_KEY + ":" + URI_DUMMY + "@" if case == "uri" else ""
        uri = (f"mongodb://{prefix}127.0.0.1:{local.server_address[1]}/?authMechanism=MONGODB-AWS"
               "&directConnection=true&retryReads=false&serverSelectionTimeoutMS=2400&socketTimeoutMS=3000")
        if case == "explicit-source":
            uri += "&authSource=$external"
        thread = threading.Thread(target=local.serve_forever, args=(0.025,), daemon=True)
        thread.start()
        try:
            env = environment(driver.adapter_env(adapter), case)
            proc = subprocess.run([adapter, uri], env=env, input=bsoncodec.encode(model.REQUEST),
                                  capture_output=True, timeout=10)
        except subprocess.TimeoutExpired:
            raise Violation("AWS helper deadline") from None
        finally:
            local.shutdown()
            thread.join()
    if proc.returncode or local.failed:
        raise Violation("AWS helper unfinished")
    state["hidden"] &= hidden(proc.stdout) and hidden(proc.stderr)
    result, = driver.decode_results(proc.stdout, 1)
    return {**state, "success": result["success"], "events": [e["name"] for e in result["events"]],
            "authError": result.get("error", {}).get("clientAuthenticate", False)}


def validate(step, sample, compared, *, refreshed=False):
    flags = {"success", "authError", "hidden", "first", "final", "temporary"}
    if (type(sample) is not dict or set(sample) != {*flags, "events", "wire", "source", "region"}
            or any(type(sample[k]) is not bool for k in flags)
            or sample["source"] not in (("updated", "none") if refreshed else ("environment", "uri", "none"))
            or sample["region"] not in (None, "us-east-1", "us-west-2", "eu-west-1", "test")
            or type(sample["wire"]) is not list or type(sample["events"]) is not list
            or any(k not in ("hello", "saslStart", "saslContinue", "find") for k in sample["wire"])
            or any(k != "find" for k in sample["events"])
            or sample["first"] != ("saslStart" in sample["wire"])
            or sample["final"] != ("saslContinue" in sample["wire"])
            or sample["final"] != (sample["source"] != "none")
            or sample["final"] != (sample["region"] is not None)
            or sample["temporary"] and not sample["final"]):
        raise ValueError("invalid AWS exchange summary")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete AWS observations")
    return result
