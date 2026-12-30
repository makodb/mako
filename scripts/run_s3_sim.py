#!/usr/bin/env python3
"""Run the working-store and journal contracts with a disposable loopback S3 simulator."""

import argparse
import collections
import logging
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Thread

import boto3
from botocore.config import Config
from moto.server import create_backend_app
from werkzeug.serving import make_server
from werkzeug.wrappers import Response

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "crates" / "mako-test-ports"))
from mako_test_ports import available_port

BUCKET = "mako-sim"


class Simulation:
    def __init__(self, directory):
        self.app = create_backend_app("s3")
        self.fault = directory / "fault"
        self.stats = collections.Counter()
        self.injected = collections.Counter()
        self.delayed = None
        self.journal = collections.Counter()
        self.uploads = set()
        self.unexpected = set()

    def __call__(self, env, respond):
        key = env["PATH_INFO"]
        method = env["REQUEST_METHOD"]

        in_journal = "/journal/j-" in key
        table = in_journal and "/probe.sst-" not in key
        if in_journal:
            if not re.search(r"/journal/j-[0-9a-f]{32}/(?:[0-9]+|probe)\.sst-[0-9a-f]{32}$", key):
                self.unexpected.add(("unexpected filename", key))
            if method == "PUT":
                if key in self.uploads or env.get("HTTP_IF_NONE_MATCH") != "*":
                    self.unexpected.add(("reused or unconditional PUT", key))
                self.uploads.add(key)
            if method == "GET" and not (env.get("HTTP_IF_MATCH") and env.get("HTTP_RANGE")):
                self.unexpected.add(("unconditional or full GET", key))

        def record(status, headers, exc=None):
            if table:
                self.journal[(method, int(status.split()[0]))] += 1
            self.stats[(method, int(status.split()[0]))] += 1
            return respond(status, headers, exc)

        try:
            fault = self.fault.read_text().strip()
        except FileNotFoundError:
            fault = ""

        def reject():
            self.injected[fault] += 1
            return Response("<Error><Code>AccessDenied</Code></Error>",
                            403, content_type="application/xml")(env, record)

        if fault == "journal-inspection":
            if method not in ("GET", "HEAD"):
                self.unexpected.add(("write during journal inspection", method, key))
                return reject()
            self.injected[fault] += 1
        if fault == "journal-probe" and in_journal and not table and method == "PUT":
            return reject()
        if fault == "journal-missing" and table and method in ("GET", "HEAD"):
            self.injected[fault] += 1
            return Response("<Error><Code>NoSuchKey</Code></Error>",
                            404, content_type="application/xml")(env, record)
        if fault == "deny-manifest" and method == "GET" and "/MANIFEST-" in key:
            return reject()
        if fault == "deny-sst" and method == "GET" and ".sst-" in key:
            return reject()
        if fault == "slow-down" and method == "GET" and ".sst-" in key:
            self.fault.unlink(missing_ok=True)
            self.injected[fault] += 1
            return Response("<Error><Code>SlowDown</Code></Error>",
                            503, content_type="application/xml")(env, record)
        old_manifest = fault == "lost-manifest" and "/MANIFEST-" in key
        lost_table = fault == "journal-lost" and table
        if method == "PUT" and (old_manifest or lost_table):
            # Execute the write, then replace its reply. The client cannot
            # infer whether the old prefix has advanced from this error.
            if old_manifest and self.delayed is None:
                old = key.removeprefix(f"/{BUCKET}/")
                with self.client.get_object(Bucket=BUCKET, Key=old)["Body"] as body:
                    self.delayed = (old, body.read())
            status = []
            reply = self.app(env, lambda code, *args: status.append(code))
            try:
                list(reply)
            finally:
                if hasattr(reply, "close"):
                    reply.close()
            if not status[0].startswith("200"):
                raise RuntimeError(f"object did not reach the simulator: {status}")
            return reject()
        if fault == "replay" and method == "PUT" and "/MANIFEST-" in key:
            old, contents = self.delayed
            if old.rsplit("/", 1)[0] in key:
                raise RuntimeError("writer reused an abandoned prefix")
            self.fault.unlink()
            self.client.put_object(Bucket=BUCKET, Key=old, Body=contents)
            self.injected[fault] += 1
        return self.app(env, record)


def run(server, sim, args):
    port = server.server_port
    client = boto3.client("s3", region_name="us-east-1",
                          endpoint_url=f"http://127.0.0.1:{port}",
                          aws_access_key_id="simulation", aws_secret_access_key="simulation",
                          config=Config(proxies={}, ignore_configured_endpoint_urls=True,
                                        s3={"addressing_style": "path"}))
    client.create_bucket(Bucket=BUCKET)
    sim.client = client
    env = dict(os.environ, MAKO_S3_SIM_PORT=str(port), MAKO_S3_SIM_FAULT=str(sim.fault),
               AWS_EC2_METADATA_DISABLED="true", AWS_REGION="us-east-1")
    for name in list(env):
        if name.startswith("AWS_") and name not in ("AWS_REGION", "AWS_EC2_METADATA_DISABLED", "AWS_SDK_ROOT"):
            del env[name]
    cargo = ["cargo", "test", "--locked", "--manifest-path"]
    subprocess.run([*cargo, "src/deptran/raft/Cargo.toml", "-p", "raft-store",
                    "--features", "s3-sim", "--test", "s3_journal", "--", "--test-threads=1"],
                   cwd=ROOT, env=env, check=True, timeout=args.timeout)
    if sim.unexpected or not sim.journal["PUT", 200] or not sim.journal["GET", 206]:
        raise RuntimeError(f"unexpected or absent journal SST traffic: {sim.unexpected} {sim.journal}")
    if not all(sim.injected[f] for f in ("journal-probe", "journal-missing", "journal-lost")):
        raise RuntimeError("missing journal fault injection")
    cargo.append("crates/Cargo.toml")
    features = "s3-sim,test-hooks" + ("" if args.direct else ",replication")
    group_features = "s3-sim" + ("" if args.direct else ",masstree-engine")
    suites = [
        ["-p", "mako-rocksdb-cloud", "--features", "s3-sim", "--test", "portable", "--test", "journal"],
        ["-p", "mako-runtime", "--features", features, "--test", "s3_sim",
         "--test", "s3_raft_transfer", "--test", "rebuild", "--test", "s3_faults"],
        ["-p", "mako-rocksdb", "--features", group_features, "--test", "group"],
    ]
    for suite in suites:
        subprocess.run([*cargo, *suite, "--", "--test-threads=1"],
                       cwd=ROOT, env=env, check=True, timeout=args.timeout)
    faults = ("lost-manifest", "deny-sst", "slow-down", "replay", "deny-manifest", "journal-inspection")
    if not sim.stats["GET", 206] or not all(sim.injected[f] for f in faults):
        raise RuntimeError("missing range read or expected fault")
    if sim.unexpected:
        raise RuntimeError(f"unexpected journal requests: {sim.unexpected}")
    print("Journal response counts", sorted(sim.journal.items()))
    if any(method == "DELETE" for method, _ in sim.stats):
        raise RuntimeError("live adapter attempted reclamation")
    print("S3 response counts", sorted(sim.stats.items()))
    print("Injected failures", dict(sim.injected))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--direct", action="store_true", help="omit the Masstree native build")
    parser.add_argument("--timeout", type=int, default=1800, help="seconds per Cargo invocation")
    args = parser.parse_args()
    logging.getLogger("werkzeug").setLevel(logging.ERROR)
    with tempfile.TemporaryDirectory() as directory:
        sim = Simulation(Path(directory))
        server = make_server("127.0.0.1", available_port(), sim, threaded=True)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            run(server, sim, args)
        finally:
            server.shutdown()
            server.server_close()
            thread.join()


if __name__ == "__main__":
    main()
