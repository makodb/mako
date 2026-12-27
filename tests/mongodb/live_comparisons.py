"""Run live suites on bounded groups of isolated Mako and MongoDB pairs."""
from concurrent.futures import Future, ProcessPoolExecutor, as_completed
import json
from multiprocessing import get_context
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import traceback


def node_driver(addresses, filename):
    paths = json.loads((Path(os.environ["CARGO_TARGET_DIR"]) / "mongo-tools/paths.json").read_text())
    with tempfile.TemporaryDirectory(dir=paths["node_project"]) as directory:
        script = Path(directory) / filename
        shutil.copyfile(Path(__file__).with_name(script.name), script)
        if filename == "connection_diagnostic_driver.mjs":
            inventory = Path(__file__).with_name("command_discovery.json")
            shutil.copyfile(inventory, script.with_name(inventory.name))
        subprocess.run([paths["node"], str(script), json.dumps(addresses)], check=True, timeout=90)
    return 1


def shared_node_drivers(addresses):
    # The security suites run their own Node clients with an authenticated
    # fixture or a certificate and subject. The shared clients take a JSON
    # address pair and can run against an ordinary standalone server.
    separate = {"authorization_driver.mjs", "tls_driver.mjs"}
    drivers = sorted(path.name for path in Path(__file__).parent.glob("*driver.mjs")
                     if path.name not in separate)
    for driver in drivers:
        print(f"Starting Node client {driver}", flush=True)
        node_driver(addresses, driver)
    return drivers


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


def file_digest(path):
    import hashlib
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def staged_identity():
    import pymongo
    import re
    import sys
    revision = os.environ.get("MAKO_MONGODB_SOURCE_REVISION", "")
    if not re.fullmatch(r"tree-[0-9a-f]{40,64}", revision):
        raise ValueError("use mongodb_container.sh --staged to resume a full comparison")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    return {"source": revision, "python": sys.version, "pymongo": pymongo.version,
            "mako": file_digest(target / "debug/mako-mongodb"),
            "mongod": file_digest(paths["mongod"])}


def completed_group(results, group, part, identity):
    if identity is None:
        return None
    try:
        record = json.loads((results / "checks.json").read_text())
    except (FileNotFoundError, UnicodeDecodeError, json.JSONDecodeError):
        return None
    if (not isinstance(record, dict) or record.get("identity") != identity
            or record.get("binary_sha256") != identity["mako"] or "part" not in record
            or type(record["part"]) is not type(part) or record["part"] != part):
        return None
    counts = record.get("checks")
    version = record.get("reference_version")
    if (not isinstance(version, str) or not version or not isinstance(counts, dict)
            or list(counts) != list(group)
            or any(type(n) is not int or n <= 0 for n in counts.values())):
        return None
    return version, record["binary_sha256"], counts


def compare_group(suites, results, part=None, identity=None):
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
    if identity is not None and identity["mako"] != digest:
        raise RuntimeError("Mako executable changed during comparison")
    receipt.write_text(json.dumps({"reference_version": version, "binary_sha256": digest,
                                   "part": part, "checks": counts, "identity": identity}, indent=2) + "\n")
    return version, digest, counts


def isolated_node_drivers(results):
    # Raw BSON tests can leave non-UTF-8 field paths in the reference
    # server's in-memory log. A fresh pair preserves strict Node decoding
    # of getLog and keeps the raw-byte coverage in the Python suite.
    drivers = []

    def run(addresses, client):
        drivers.extend(shared_node_drivers(addresses))
        return len(drivers)

    version, digest, _ = compare_group({"node_all": run}, results / "node")
    return version, digest, drivers


def compare(suites, results, jobs, partitions=None, *, resume=False, keep_going=False):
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
    source = staged_identity() if resume else None
    failures = []
    with ProcessPoolExecutor(max_workers=min(jobs, len(groups)),
                             mp_context=get_context("spawn")) as pool:
        pending = {}
        for i, (group, part) in enumerate(groups):
            directory = results / f"group-{i}"
            saved = completed_group(directory, group, part, source)
            if saved is None:
                future = pool.submit(compare_group, group, directory, part, source)
            else:
                print(f"Reusing {directory.name} with {sum(saved[2].values())} checks", flush=True)
                future = Future()
                future.set_result(saved)
            pending[future] = group
        try:
            for future in as_completed(pending):
                try:
                    version, digest, group_counts = future.result()
                except Exception as error:
                    if not keep_going:
                        raise
                    # Report the cause immediately while other groups run.
                    traceback.print_exception(error)
                    failures.append(", ".join(pending[future]))
                    continue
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
    if failures:
        raise RuntimeError(f"{len(failures)} comparison groups failed: " + " | ".join(failures))
    for name in suites:
        if name in parts:
            print(f"{name} passed {counts[name]} comparisons in {parts[name]} parts", flush=True)
    version, digest = identity
    return version, digest, {name: counts[name] for name in suites}
