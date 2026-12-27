"""Read only ephemeral file labels in an isolated libmongoc provider process."""

from contextlib import ExitStack
from pathlib import Path
import socket
import subprocess
from tempfile import TemporaryDirectory

import bsoncodec
import deadline_samples
import driver
from mongo80 import oidc, oidc_files as model
from mongo80.terms import same_pattern, Violation
import oidc_target as base
import wire


LABELS = {k: i for i, k in enumerate((*model.VARIABLES, "updated"), 1)}


def populate(folder, keys, environment):
    for variable in model.VARIABLES.values():
        environment.pop(variable, None)
    for key in keys:
        path = folder / key
        path.touch(mode=0o600, exist_ok=False)
        path.write_text(f"local-protocol-fixture-{LABELS[key]}")
        environment[model.VARIABLES[key]] = str(path)


class Files(base.Peer):
    def __init__(self, sockets, port, req, folder):
        super().__init__(sockets, port)
        self.files = []
        self.sources = req["files"]
        self.refresh = req["refresh"]
        self.folder = folder

    def check_credential(self, doc):
        # Accept only labeled local inputs. The application server never sees SASL data.
        choices = ["updated", *self.sources] if self.refresh and self.files else self.sources
        for key in choices:
            try:
                base.credential(doc, LABELS[key], False)
            except Violation:
                continue
            self.files.append(key)
            break
        else:
            raise Violation("unrecognized fixture input")
        if self.refresh and len(self.files) == 1:
            (self.folder / "azure").write_text(f"local-protocol-fixture-{LABELS['updated']}")


def observe(port, plan, adapter):
    if type(port) is not int or not 0 < port < 65536 or not any(same_pattern(plan, p) for p in model.histories()):
        raise ValueError("a registered local OIDC file case is required")
    req = plan.steps[0].request
    with ExitStack() as stack:
        folder = Path(stack.enter_context(TemporaryDirectory()))
        peer = Files(stack, port, req, folder)
        env = dict(driver.adapter_env(adapter))
        populate(folder, req["files"], env)
        uri = peer.uri() + "&authMechanismProperties=ENVIRONMENT:" + req["environment"]
        controller = stack.enter_context(wire.connect(port))
        channel, child = socket.socketpair()
        stack.enter_context(channel)
        stack.enter_context(child)
        channel.settimeout(10)
        issue = oidc.control("find") if req["refresh"] else None
        activations = 0
        with subprocess.Popen([adapter, uri], stdin=child, stdout=child, stderr=subprocess.DEVNULL, env=env) as proc:
            child.close()
            try:
                if issue:
                    before = base.activate(controller, issue)
                try:
                    channel.sendall(bsoncodec.encode(req))
                    result, transcript = peer.call(channel, 1, issue)
                finally:
                    if issue:
                        off = {"configureFailPoint": "failCommand", "mode": "off"}
                        activations = base.activate(controller, off) - before
                channel.shutdown(socket.SHUT_WR)
                if proc.wait(timeout=8) or channel.recv(1):
                    raise Violation("unconfirmed provider client exit")
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
    return {"success": result["success"], "authError": result.get("error", {}).get("clientAuthenticate", False),
            "finds": [e["name"] for e in result["events"]], "files": peer.files,
            "wire": transcript, "activations": activations}


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != set(step.expect.fields)
            or any(type(sample[k]) is not bool for k in ("success", "authError"))
            or type(sample["activations"]) is not int or sample["activations"] < 0
            or any(type(sample[k]) is not list for k in ("files", "wire", "finds"))
            or any(type(k) is not str or k not in LABELS for k in sample["files"])
            or any(k not in ("hello", "saslStart", "find") for k in sample["wire"])
            or sample["wire"].count("saslStart") != len(sample["files"])
            or any(k != "find" for k in sample["finds"])):
        raise ValueError("invalid OIDC file observation")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete OIDC file observations")
    return result
