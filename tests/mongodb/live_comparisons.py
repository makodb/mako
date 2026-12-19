"""Run live suites on bounded groups of isolated Mako and MongoDB pairs."""
from concurrent.futures import ProcessPoolExecutor, as_completed
import json
from multiprocessing import get_context
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time


def worker_count(variable):
    try:
        jobs = int(os.environ.get(variable, "1"))
        if jobs < 1:
            raise ValueError
    except ValueError:
        raise ValueError(f"{variable} must be a positive integer") from None
    return jobs


def run_cases(suites, addresses, client, label, part=None):
    counts = {}
    for name, suite in suites.items():
        started = time.monotonic()
        print(f"Starting {name} in {label}", flush=True)
        options = {} if part is None else {"part": part}
        try:
            count = suite(addresses, client, **options)
            if type(count) is not int or count <= 0:
                raise AssertionError(f"{name} ran no checks")
        except Exception:
            print(f"Failed {name} in {label}", flush=True)
            raise
        counts[name] = count
        elapsed = time.monotonic() - started
        if part is None:
            print(f"{name} passed {count} comparisons in {elapsed:.2f}s", flush=True)
        else:
            print(f"{name} part {part} completed {count} checks in {elapsed:.2f}s", flush=True)
    return counts


def compare_group(suites, results, part=None):
    # Each group owns both databases and both logs. Between suites in
    # this group the servers stay up and the driver gets a new client.
    from integration import client, mako_server, process, wait_ready
    target = Path(os.environ["CARGO_TARGET_DIR"])
    binary = target / "debug/mako-mongodb"
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results.mkdir(exist_ok=True)
    receipt = results / "checks.json"
    receipt.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="mongodb-compare-") as temporary:
        data = Path(temporary) / "mongo"
        data.mkdir()
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        reference = f"127.0.0.1:{port}"
        with (results / "mongo.log").open("w") as reference_log, (results / "mako.log").open("w") as mako_log:
            with process([paths["mongod"], "--dbpath", str(data), "--bind_ip", "127.0.0.1",
                          "--port", str(port), "--nounixsocket"], stdout=reference_log, stderr=subprocess.STDOUT) as child:
                wait_ready(reference, child)
                with client(reference) as connection:
                    version = connection.server_info()["version"]
                with mako_server(binary, Path(temporary) / "mako", mako_log) as (address, digest):
                    counts = run_cases(suites, [address, reference], client, results.name, part)
    receipt.write_text(json.dumps({"reference_version": version, "binary_sha256": digest,
                                   "part": part, "checks": counts}, indent=2) + "\n")
    return version, digest, counts


def compare(suites, results, jobs, partitions=None):
    if not suites:
        raise ValueError("select at least one comparison")
    parts = partitions or {}
    results.mkdir(exist_ok=True)
    if jobs == 1 or (len(suites) == 1 and next(iter(suites)) not in parts):
        return compare_group(suites, results)
    # Bound the amount of retained database state as well as concurrency.
    # Spawn fresh interpreters so PyMongo and test module globals stay local.
    groups = [({name: suite}, part) for name, suite in suites.items() for part in range(parts.get(name, 0))]
    rest = [(name, suite) for name, suite in suites.items() if name not in parts]
    size = max(1, min(4, (len(rest) + jobs - 1) // jobs))
    groups.extend((dict(rest[i:i + size]), None) for i in range(0, len(rest), size))
    counts = {}
    identity = None
    with ProcessPoolExecutor(max_workers=min(jobs, len(groups)),
                             mp_context=get_context("spawn")) as pool:
        pending = {pool.submit(compare_group, group, results / f"group-{i}", part): group
                   for i, (group, part) in enumerate(groups)}
        try:
            for future in as_completed(pending):
                version, digest, group_counts = future.result()
                if group_counts.keys() != pending[future].keys():
                    raise RuntimeError("incomplete comparison group")
                if identity is None:
                    identity = version, digest
                elif identity != (version, digest):
                    raise RuntimeError("server version or executable changed during live comparisons")
                for name, checked in group_counts.items():
                    counts[name] = counts.get(name, 0) + checked
        finally:
            for future in pending:
                future.cancel()
    for name in suites:
        if name in parts:
            print(f"{name} passed {counts[name]} comparisons in {parts[name]} parts", flush=True)
    version, digest = identity
    return version, digest, {name: counts[name] for name in suites}
