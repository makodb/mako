"""Private OIDC handshake with fixed Community reads and no external identity provider."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory

import deadline_samples
from mongo80 import oidc, oidc_providers as model
from mongo80.terms import same_pattern, Violation
import oidc_files_target as files
import oidc_human_target as human
import oidc_provider_client as child
import oidc_target as base
import sources


class Peer(human.Peer):
    def result(self, conn, doc):
        if next(iter(doc)) != "saslStart":
            return super().result(conn, doc)
        choices = {"test": files.LABELS["test"], "azure": files.LABELS["azure"], "aws": files.LABELS["aws"]}
        if self.req["properties"]["ENVIRONMENT"] in child.TAGS:
            choices = child.TAGS
        for key, label in choices.items():
            try:
                base.credential(doc, label, False)
            except Violation:
                continue
            self.sample["labels"].append(key)
            self.sample["wire"].append("saslStart")
            self.ready.add(conn)
            return oidc.SASL
        raise Violation("unexpected OIDC fixture label")


def application(case, port):
    with TemporaryDirectory() as tmp:
        env = {"PYTHONPATH": str(sources.SPEC), "CARGO_TARGET_DIR": str(sources.CACHE.parent)}
        paths = {"aks": ["azure"], "eks": ["aws"], "both": ["aws", "azure"], "test": ["test"]}
        if case in paths:
            files.populate(Path(tmp), paths[case], env)
        command = [sys.executable, "-B", str(Path(child.__file__)), case, str(port)]
        result = subprocess.run(command, env=env, capture_output=True, timeout=16)
        if result.returncode:
            raise Violation("provider subprocess failed")
        return json.loads(result.stdout)


def observe(port, req):
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("registered provider read required")
    sample = {"wire": [], "labels": []}
    with ExitStack() as stack:
        peer = Peer(stack, port, req, sample)
        sender, notify = socket.socketpair()
        stack.enter_context(sender)
        stack.enter_context(notify)
        executor = stack.enter_context(ThreadPoolExecutor(max_workers=1))
        future = executor.submit(application, req["case"], peer.listener.getsockname()[1])
        future.add_done_callback(lambda _: sender.sendall(b"1"))
        sample.update(peer.service(future, notify))
    return sample


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != {"wire", "labels", "result", "reportedBody", "requests"}
            or sample["result"] not in ("ok", "error")
            or type(sample["reportedBody"]) is not bool or sample["result"] == "ok" and sample["reportedBody"]
            or any(type(sample[k]) is not list for k in ("wire", "labels", "requests"))
            or any(v not in ("test", "azure", "aws", "gcp") for v in sample["labels"])
            or any(v not in ("saslStart", "find") for v in sample["wire"])
            or sample["wire"].count("saslStart") != len(sample["labels"])
            or any(type(row) is not dict or set(row) != {"method", "query", "headers", "bounded"}
                   or type(row["method"]) is not str
                   or any(type(row[k]) is not bool for k in ("query", "headers", "bounded"))
                   for row in sample["requests"])):
        raise ValueError("invalid provider observation")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete provider observations")
    return result
