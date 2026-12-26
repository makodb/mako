"""Exercise the adapter against a disposable loopback S3 service."""

import logging
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from tempfile import TemporaryDirectory
from threading import Thread
from urllib.parse import parse_qs

import boto3
from botocore.config import Config
from moto.server import create_backend_app
from werkzeug.serving import make_server
from werkzeug.wrappers import Response


BUCKET = "mako-probe"


class Trace:
    def __init__(self):
        self.app = create_backend_app("s3")
        self.calls = []
        self.intercept = None

    def __call__(self, env, start_response):
        path = env["PATH_INFO"]
        method = env["REQUEST_METHOD"]
        key = path.removeprefix("/" + BUCKET + "/")
        query = parse_qs(env["QUERY_STRING"])
        row = (method, path, query.get("prefix", [""])[0], env.get("HTTP_RANGE"),
               env.get("HTTP_IF_MATCH"), env.get("HTTP_IF_NONE_MATCH"))

        def start(status, headers, exc_info=None):
            self.calls.append((*row, int(status.split()[0])))
            return start_response(status, headers, exc_info)

        if method == "PUT" and key.endswith("-badput"):
            return Response("<Error><Code>InvalidRequest</Code></Error>",
                            400, content_type="application/xml")(env, start)
        if method == "GET" and ".sst-" in key and self.intercept:
            if self.intercept == "deny":
                return Response("<Error><Code>AccessDenied</Code></Error>",
                                403, content_type="application/xml")(env, start)
            if self.intercept == "short":
                return Response(b"truncated", 206)(env, start)
        return self.app(env, start)


def ensure(ok, message):
    if not ok:
        raise RuntimeError(message)


def suite(binary, port, root, trace):
    s3 = boto3.client("s3", endpoint_url=f"http://127.0.0.1:{port}",
                      region_name="us-east-1", aws_access_key_id="test",
                      aws_secret_access_key="test",
                      config=Config(proxies={}, ignore_configured_endpoint_urls=True))
    s3.create_bucket(Bucket=BUCKET)
    env = {
        "HOME": str(root), "PATH": "/usr/bin:/bin",
        "LD_LIBRARY_PATH": os.environ.get("LD_LIBRARY_PATH", ""),
        "AWS_EC2_METADATA_DISABLED": "true", "AWS_REGION": "us-east-1",
        "NO_PROXY": "127.0.0.1", "ROCKSDB_CLOUD_BUCKET_PREFIX": "wrong.",
    }
    count = 0

    def run(prefix, action, sync="fsync", expect_failure=False, existing=None):
        nonlocal count
        count += 1
        target = existing or (root / str(count))
        if existing is None:
            target.mkdir()
        trace.calls.clear()
        p = subprocess.run([binary, str(port), prefix, action, str(target), sync],
                           env=env, cwd=root, capture_output=True, text=True,
                           timeout=45)
        ensure(p.returncode == (1 if expect_failure else 0),
               f"{prefix} {action} exited {p.returncode}: {p.stderr}\n{trace.calls}")
        ensure(not list(target.glob("*.sst-*")) or action == "faults",
               "unexpected local copy of remote SST")
        base = "/" + BUCKET
        for method, path, listed, _, _, _, _ in trace.calls:
            ensure(method != "DELETE", "adapter attempted deletion")
            if path in (base, base + "/"):
                ensure(method == "HEAD" or (method == "GET" and listed == prefix + "/"),
                       f"unexpected bucket operation {method} {path} {listed}")
            else:
                ensure(path.startswith(f"{base}/{prefix}/"), f"unscoped access {path}")
        return trace.calls.copy()

    for prefix in ("", "/absolute", "nested/../peer", "nested//peer", "nested/"):
        ensure(not run(prefix, "invalid"), "invalid prefix reached S3")
    faults = run("nested/generation", "faults")
    puts = [c for c in faults if c[0] == "PUT"]
    ensure(len(puts) == 5 and all(c[1].endswith("-badput") and c[-1] == 400
                                  for c in puts[:3]), f"unexpected failed puts: {puts}")
    ensure([c[-1] for c in puts[3:]] == [200, 412], "SST overwrite succeeded")
    print("PASS CLOUDMANIFEST structure and epoch suffix validation")
    print("PASS prefix isolation, no delete/create, lock, close, upload, rename and both sync errors")

    for sync in ("fsync", "fdatasync"):
        for action in ("write", "crash"):
            prefix = f"replica-1/{sync}/{action}"
            created = run(prefix, action, sync)
            slot = next(i for i, c in enumerate(created) if c[0] == "PUT"
                        and ".sst-" in c[1] and c[5] == "*" and c[-1] == 200)
            ensure(any(c[0] == "PUT" and "/MANIFEST-" in c[1] and c[-1] == 200
                       for c in created[slot + 1:]), "no publication after SST upload")

            reopened = run(prefix, "read", sync)
            ranges = [c for c in reopened if c[0] == "GET" and ".sst-" in c[1]]
            ensure(ranges and all(c[3] and c[4] and c[-1] == 206 for c in ranges),
                   f"expected ETag-pinned range requests, got {ranges}")
            ensure(any(re.match(r"bytes=[1-9]", c[3]) for c in ranges),
                   "expected a partial read at a nonzero offset")
            print(f"PASS {sync} {action}, cold reopen at 100, {len(ranges)} range GETs")

    prefix = "replica-2/strict"
    run(prefix, "write")
    local = root / str(count)
    run(prefix, "read", existing=local)
    run(prefix, "write", expect_failure=True)
    (local / "IDENTITY").write_text("foreign")
    (local / "preserve").write_text("keep")
    rejected = run(prefix, "read", expect_failure=True, existing=local)
    ensure((local / "IDENTITY").read_text() == "foreign"
           and (local / "preserve").read_text() == "keep"
           and not any(c[0] == "PUT" for c in rejected),
           "foreign image was mutated during reopen")
    print("PASS strict reopen, reused prefix and foreign identity refusal")

    for fault in ("short", "deny"):
        trace.intercept = fault
        calls = run("replica-1/fsync/write", "read", expect_failure=True)
        ensure(any(c[0] == "GET" and ".sst-" in c[1] for c in calls),
               "fault was never injected")
        print(f"PASS {fault} response fails closed")

    # Exercise the offline CLI on actual adapter output, including the DBID
    # mapping, after both owners have exited. The control files model the
    # exclusive lease protocol implemented by the Rust generation owner.
    trace.intercept = None
    cleanup = Path(__file__).resolve().parents[3] / "scripts/s3_sim_cleanup.py"
    control = root / "control"
    control.mkdir()
    (control / "LOCK").touch()
    old, current = ("s3-" + char * 32 for char in ("a", "b"))
    for name in (old, current):
        run("replica-3/" + name, "write")
        (control / (name + ".lease")).touch()
        (control / (name + ".location")).write_text(
            f"http://127.0.0.1:{port}/{BUCKET}/replica-3/{name}")
    (control / "CURRENT").write_text(current)
    trace.calls.clear()
    subprocess.run([sys.executable, cleanup, "retire", control, old, "--grace-seconds", "1"],
                   check=True, timeout=30)
    ensure(not any(c[0] == "DELETE" for c in trace.calls), "retire deleted an object")
    time.sleep(1.1)
    subprocess.run([sys.executable, cleanup, "delete", control, old, "--confirm"],
                   check=True, timeout=30)
    deleted = [c for c in trace.calls if c[0] == "DELETE"]
    ensure(deleted and all(c[1].startswith(f"/{BUCKET}/replica-3/{old}/") and c[4]
                           and c[-1] == 204 for c in deleted), "unfenced delete")
    run("replica-3/" + current, "read")
    print("PASS offline cleanup of a retired generation and cold reopen of its replacement")


if __name__ == "__main__":
    logging.getLogger("werkzeug").setLevel(logging.ERROR)
    trace = Trace()
    with TemporaryDirectory() as root, make_server("127.0.0.1", 0, trace,
                                                   threaded=True) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            suite(Path(sys.argv[1]).resolve(), server.server_port, Path(root), trace)
        finally:
            server.shutdown()
            thread.join()
