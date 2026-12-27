"""Inventory the Rust driver's JSON specifications for a plain V1 replica set."""

from collections import Counter
from hashlib import sha256
import json


# Each path is relative to the driver's spec/ directory. The names are libtest
# entry points for run_unified_tests in driver/src/test, including the three
# logging suites enabled by tracing-unstable.
RUNNERS = {
    "causal-consistency": "test::spec::causal_consistency::run_unified",
    "change-streams/unified": "test::spec::change_streams::run_unified",
    "client-backpressure": "test::client::backpressure_run_unified",
    "collection-management": "test::spec::collection_management::run_unified",
    "command-logging-and-monitoring/logging": "test::spec::trace::command_logging_unified",
    "command-logging-and-monitoring/monitoring": "test::spec::command_monitoring::command_monitoring_unified",
    "connection-monitoring-and-pooling/logging": "test::spec::trace::connection_logging_unified",
    "crud/unified": "test::spec::crud::run_unified",
    "index-management": "test::index_management::run_unified",
    "mongodb-handshake/unified": "test::spec::handshake::run_unified",
    "read-write-concern/operation": "test::spec::read_write_concern::operation",
    "read-write-concern/write-concern-errors": "test::spec::read_write_concern::write_concern_errors",
    "retryable-reads/unified": "test::spec::retryable_reads::run_unified",
    "retryable-writes/unified": "test::spec::retryable_writes::run_unified",
    "run-command/unified": "test::spec::run_command::run_unified",
    "server-discovery-and-monitoring/unified": "test::spec::sdam::run_unified",
    "server-selection/logging": "test::spec::trace::server_selection_logging_unified",
    "sessions": "test::spec::sessions::run_unified",
    "transactions/unified": "test::spec::transactions::run_unified_base_api",
    "transactions-convenient-api/unified": "test::spec::transactions::run_unified_convenient_api",
    "versioned-api": "test::spec::versioned_api::run_unified",
}

GRIDFS = "GridFS is outside V1"
CSFLE = "requires client-side encryption"
EXCLUDED_SUITES = {
    "auth/unified": "requires OIDC credentials",
    "client-side-encryption/unified": CSFLE,
    "gridfs": GRIDFS,
    "load-balancers": "requires load-balanced topology",
    "open-telemetry/operation": "requires OpenTelemetry instrumentation",
    "open-telemetry/transaction": "requires OpenTelemetry instrumentation",
}
EXCLUDED_FILES = {
    "read-write-concern/write-concern-errors/client-side-encryption.json": CSFLE,
    "read-write-concern/write-concern-errors/gridfs.json": GRIDFS,
    "retryable-reads/unified/gridfs-download-serverErrors.json": GRIDFS,
    "retryable-reads/unified/gridfs-download.json": GRIDFS,
    "retryable-reads/unified/gridfs-downloadByName-serverErrors.json": GRIDFS,
    "retryable-reads/unified/gridfs-downloadByName.json": GRIDFS,
}


def _cases(path, document):
    tests = document.get("tests")
    if not document.get("schemaVersion") or not isinstance(tests, list) or not tests:
        raise ValueError(f"missing unified tests in {path}")
    cases, seen = [], set()
    for index, test in enumerate(tests):
        description, operations = test["description"], test["operations"]
        if (not isinstance(description, str) or not description or description.splitlines() != [description] or
                description.lower() in seen or not isinstance(operations, list) or not operations):
            raise ValueError(f"ambiguous or empty test in {path}#{index}")
        seen.add(description.lower())
        cases.append({"index": index, "description": description, "operations": len(operations)})
    return cases


def classify(relative, raw):
    suite, name = relative.parent.as_posix(), relative.as_posix()
    document = json.loads(raw)
    cases = []
    if relative.parts[0] == "unified-test-format":
        # Includes deliberately malformed documents and expected failures.
        reason = "unified runner self-test"
    elif relative.parts[0] == "testdata":
        reason = "client-side encryption fixture data"
    elif suite in RUNNERS or suite in EXCLUDED_SUITES:
        reason = EXCLUDED_FILES.get(name, EXCLUDED_SUITES.get(suite))
        cases = _cases(name, document)
    elif isinstance(document, dict) and "schemaVersion" in document:
        raise ValueError(f"unclassified unified suite in {name}")
    else:
        reason = "outside unified test format"
    return {"path": name, "sha256": sha256(raw).hexdigest(), "runner": RUNNERS.get(suite),
            "reason": reason, "cases": cases}


def inventory(source):
    """Classify every JSON input, leaving runtime runOnRequirements to the driver."""
    spec = source / "spec"
    files = [classify(path.relative_to(spec), path.read_bytes())
             for path in sorted(spec.rglob("*.json"), key=str)]

    # Verify the complete census on every run including offline cache hits.
    active = [file for file in files if file["reason"] is None]
    counts = (len(files), sum(bool(file["cases"]) for file in files), sum(len(file["cases"]) for file in files),
              len(active), sum(len(file["cases"]) for file in active))
    if counts != (1357, 578, 2323, 404, 1722) or {file["runner"] for file in active} != set(RUNNERS.values()):
        raise ValueError(f"review changes to the Rust 3.11.0 test inventory {counts}")
    return files


def check_runners(files, listing):
    """Require a unique executable test for each active suite in libtest --list."""
    names = Counter(listing.splitlines())
    for runner in {file["runner"] for file in files if file["reason"] is None}:
        if names[f"{runner}: test"] != 1:
            raise ValueError(f"expected exactly one Rust test named {runner}")
