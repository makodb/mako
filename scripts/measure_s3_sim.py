#!/usr/bin/env python3
"""Measure a deterministic single-client RocksDB workload locally and on Moto.

Install moto[server] and configure the adapter's normal native build environment.
For example, run scripts/measure_s3_sim.py --output measure.json --max-read-p99-us 5000.
Budgets apply only to the simulator. This exercise cannot predict AWS latency or billing.
"""
import argparse
from collections import Counter
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Lock, Thread
from time import monotonic, sleep

import boto3
from botocore.config import Config
from flask import request
from moto.server import create_backend_app
from werkzeug.serving import make_server, WSGIRequestHandler


ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "crates" / "mako-test-ports"))
from mako_test_ports import available_port

BUCKET = "mako-sim"
FOREGROUND = ("insert", "overwrite", "first_pass", "warm_pass", "missing")


def build(release):
    command = [
        "cargo", "build", "--locked", "--manifest-path", "crates/Cargo.toml",
        "-p", "mako-rocksdb-cloud", "--features", "s3-sim", "--example",
        "sim_bench", "--message-format=json",
    ]
    if release:
        command.append("--release")
    result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True)
    binary = None
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if record.get("executable") and record["target"]["name"] == "sim_bench":
            binary = record["executable"]
        if record.get("message", {}).get("level") == "error":
            print(record["message"]["rendered"], file=sys.stderr)
    result.check_returncode()
    if not binary:
        raise RuntimeError("no simulator benchmark binary produced")
    return binary


class QuietHandler(WSGIRequestHandler):
    def log_request(self, *args, **kwargs):
        pass


def serve():
    # The standalone S3 application has no route to an AWS service.
    app = create_backend_app("s3")
    meter = Counter()
    guard = Lock()

    @app.before_request
    def uploaded():
        # Read through Flask's cache so the emulator sees the same body.
        length = len(request.get_data(cache=True))
        with guard:
            meter["requests"] += 1
            meter["request_body_bytes"] += length
            meter[request.method] += 1
            if request.method == "GET" and "prefix" in request.args:
                meter["list_gets"] += 1

    @app.after_request
    def downloaded(response):
        with guard:
            if request.method != "HEAD":
                meter["response_body_bytes"] += len(response.get_data())
            if request.method == "GET" and response.status_code == 206:
                meter["range_gets"] += 1
            meter[f"status_{response.status_code}"] += 1
        return response

    server = make_server("127.0.0.1", available_port(), app, threaded=True, request_handler=QuietHandler)
    Thread(target=server.serve_forever, daemon=True).start()
    return server, meter


def disk_bytes(root):
    # Native checkpoints may hard-link live tables. Count each allocation once.
    sizes = {}
    for directory, _, files in os.walk(root):
        for name in files:
            try:
                st = (Path(directory) / name).stat(follow_symlinks=False)
            except FileNotFoundError:
                continue  # Racing a flush or compaction.
            sizes[st.st_dev, st.st_ino] = st.st_blocks * 512
    return sum(sizes.values())


def sample(binary, port, args, prefix="bench", probe=None):
    with tempfile.TemporaryDirectory(prefix="mako-storage-bench-") as folder:
        peak = 0
        start = monotonic()
        env = dict(os.environ, AWS_EC2_METADATA_DISABLED="true", NO_PROXY="127.0.0.1",
                   no_proxy="127.0.0.1")
        command = [binary, folder, str(port), str(args.records), str(args.value_bytes), prefix]
        if probe is not None:
            command.extend(map(str, probe))
        with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, env=env) as proc:
            try:
                while True:
                    # wait4 measures only this child, excluding Cargo and Moto.
                    pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
                    if pid:
                        proc.returncode = os.waitstatus_to_exitcode(status)
                        break
                    peak = max(peak, disk_bytes(folder))
                    if monotonic() - start > args.timeout:
                        raise TimeoutError("timed out running simulator benchmark")
                    sleep(0.005)
            except BaseException:
                proc.kill()
                raise
            if proc.returncode:
                raise subprocess.CalledProcessError(proc.returncode, command)
            lines = proc.stdout.read().splitlines()
        peak = max(peak, disk_bytes(folder))

    phases = {}
    result = {
        "sampled_peak_allocated_bytes": peak, "phases": phases,
        "user_cpu_seconds": round(usage.ru_utime, 6),
        "system_cpu_seconds": round(usage.ru_stime, 6),
    }
    for line in lines:
        kind, name, *numbers = line.split()
        if kind == "counter":
            result[name] = int(numbers[0])
        elif kind == "phase":
            count, elapsed, p50, p99 = map(int, numbers)
            phases[name] = {
                "count": count, "total_ms": elapsed / 1e6,
                "ops_per_second": count * 1e9 / elapsed,
                "p50_us": p50 / 1000, "p99_us": p99 / 1000,
            }
        else:
            raise RuntimeError(f"unexpected benchmark output {line!r}")
    workload = FOREGROUND if probe is None else ("first_pass", "warm_pass")
    ops = sum(phases[p]["count"] for p in workload)
    result["foreground_ops"] = ops
    result["foreground_ops_per_second"] = 1000 * ops / sum(phases[p]["total_ms"] for p in workload)
    return result


def remote(binary, args, probe=None):
    server, meter = serve()
    try:
        client = boto3.client("s3", endpoint_url=f"http://127.0.0.1:{server.server_port}",
                              aws_access_key_id="simulation", aws_secret_access_key="simulation",
                              region_name="us-east-1", config=Config(proxies={}))
        client.create_bucket(Bucket=BUCKET)
        meter.clear()
        # Moto backends share a process even across distinct loopback ports.
        prefix = "bench" if probe is None else f"probe-{probe[0]}-{probe[1]}"
        sim = sample(binary, server.server_port, args, prefix, probe)
        sim["http"] = dict(meter)
        if meter["range_gets"] == 0:
            raise RuntimeError("no remote SST range reads observed")
        sim["requests_per_op"] = meter["requests"] / sim["foreground_ops"]
        sim["transferred_bytes_per_op"] = (
            meter["request_body_bytes"] + meter["response_body_bytes"]) / sim["foreground_ops"]
        reads = meter["GET"] + meter["HEAD"] - meter["list_gets"]
        other = meter["requests"] - reads
        pages = client.get_paginator("list_objects_v2").paginate(Bucket=BUCKET, Prefix=prefix + "/")
        sim["retained_s3_bytes"] = sum(o["Size"] for page in pages for o in page.get("Contents", []))
        requests = (reads * args.read_rate + other * args.other_rate) / 1000
        storage = sim["retained_s3_bytes"] * args.storage_rate / (1 << 30)
        sim["illustrative_units"] = {
            "requests": requests, "one_month_storage": storage, "total": requests + storage,
        }
        return sim
    finally:
        server.shutdown()
        server.server_close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--records", type=int, default=1024)
    parser.add_argument("--value-bytes", type=int, default=512)
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--max-checkpoint-ms", type=float)
    parser.add_argument("--max-read-p99-us", type=float)
    parser.add_argument("--max-peak-bytes", type=int)
    parser.add_argument("--max-rss-bytes", type=int)
    parser.add_argument("--max-requests-per-op", type=float)
    parser.add_argument("--read-rate", type=float, default=1, help="units per 1000 GET/HEAD")
    parser.add_argument("--other-rate", type=float, default=2, help="units per 1000 other requests including LIST")
    parser.add_argument("--storage-rate", type=float, default=1, help="units per GiB-month")
    parser.add_argument("--compare-cache-bytes", type=int, help="also test a small LRU cache")
    parser.add_argument("--compare-readahead-bytes", type=int, help="also test explicit scan readahead")
    args = parser.parse_args()
    if not (2 <= args.records <= 1_000_000 and args.value_bytes >= 8
            and args.records * args.value_bytes <= (128 << 20) and args.timeout > 0):
        parser.error("use 2..1000000 records, >=8 bytes each, <=128 MiB total, positive timeout")
    for key, value in vars(args).items():
        if value is None:
            continue
        if (key.startswith("max_") or key.endswith("_rate")) and (value < 0 or not math.isfinite(value)):
            parser.error("use nonnegative finite budgets and rates")
        if key.startswith("compare_") and not 4096 <= value <= 128 << 20:
            parser.error("use 4 KiB to 128 MiB for cache or readahead")
    binary = build(args.release)
    report = {
        "backend": "loopback Moto, one replica, remote deletion disabled",
        "profile": "release" if args.release else "dev",
        "records": args.records,
        "value_bytes": args.value_bytes,
        "illustrative_model": {
            "units_per_1000_get_head": args.read_rate,
            "units_per_1000_other_including_list": args.other_rate,
            "units_per_retained_gib_month": args.storage_rate,
            "assumptions": ("Synthetic units only. Multiply each request count by its rate / 1000, "
                            "add retained bytes / 2^30 times storage rate for one month. "
                            "Count all statuses. Exclude transfer, compute and other charges."),
        },
        "method": ("Identical sync writes, half overwritten, explicit flushes and compaction, "
                   "native local vs portable simulator checkpoint, fresh DB handles, "
                   "two read passes and in-range misses. Disk sampled every ~5 ms, including "
                   "checkpoint. HTTP body totals include all phases, excluding fixture setup "
                   "and accounting. Per-op totals divide by foreground operations. Linux wait4 "
                   "CPU and /proc/self/status VmHWM cover the workload process, including "
                   "verification, and exclude the emulator."),
        "local": sample(binary, 0, args),
    }
    report["simulator"] = sim = remote(binary, args)
    if args.compare_cache_bytes or args.compare_readahead_bytes:
        report["probe_method"] = (
            "Separate fresh simulator runs, one column family, one batch and flush, "
            "one scan without filling cache then two point-read passes. HTTP totals "
            "include the scan. Foreground operations count only point reads. "
            "Default readahead permits RocksDB automatic prefetch. Budgets apply to the main run."
        )
        report["probes"] = probes = {"default": remote(binary, args, (0, 0))}
        if args.compare_cache_bytes:
            probes["lru"] = remote(binary, args, (args.compare_cache_bytes, 0))
        if args.compare_readahead_bytes:
            probes["readahead"] = remote(binary, args, (0, args.compare_readahead_bytes))

    checks = {
        "checkpoint_ms": (args.max_checkpoint_ms, sim["phases"]["checkpoint"]["total_ms"]),
        "read_p99_us": (args.max_read_p99_us, sim["phases"]["first_pass"]["p99_us"]),
        "peak_bytes": (args.max_peak_bytes, sim["sampled_peak_allocated_bytes"]),
        "rss_bytes": (args.max_rss_bytes, sim["peak_rss_bytes"]),
        "requests_per_op": (args.max_requests_per_op, sim["requests_per_op"]),
    }
    report["budgets"] = {
        name: {"limit": limit, "measured": measured, "passed": measured <= limit}
        for name, (limit, measured) in checks.items() if limit is not None
    }
    text = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if args.output:
        args.output.write_text(text)
    else:
        print(text, end="")
    return int(any(not b["passed"] for b in report["budgets"].values()))


if __name__ == "__main__":
    raise SystemExit(main())
