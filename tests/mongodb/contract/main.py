"""Single entry point for MongoDB interface specification maintenance."""

import argparse
from concurrent.futures import ProcessPoolExecutor
from datetime import datetime, timezone
import json
import multiprocessing
import sys
import time
import unittest

import sources
import contract
import contract_export
import offline_checks


def check(jobs=offline_checks.DEFAULT_JOBS):
    # Invalid histories raise before the suite cache is populated. Compile
    # once here so every dependent test need not repeat the same failure.
    prepared = datetime.now(timezone.utc).isoformat()
    start = time.monotonic()
    contract.compile_plans("all")
    import prerequisites
    prerequisites.verify()
    tests = unittest.defaultTestLoader.discover(str(sources.HOME))
    with offline_checks.shared_coverage():
        preparation = round(time.monotonic() - start, 3)
        print(f"Compiled contract and discovered tests in {preparation:.3f}s", file=sys.stderr, flush=True)
        checked = datetime.now(timezone.utc).isoformat()
        result = offline_checks.evaluate(tests, jobs)
    return {**result, "preparationSeconds": preparation, "preparationUTC": prepared, "checksUTC": checked}


def check_modules(names, jobs):
    """Offline feedback only. A deployment always runs check() in full."""
    files = {p.stem: p for p in sources.HOME.glob("test_*.py") if p.is_file()}
    if not names or len(names) != len(set(names)) or any(n not in files for n in names):
        raise ValueError("choose distinct test module names from tests/mongodb/contract without .py")
    tests = unittest.TestSuite()
    for name in names:
        group = unittest.defaultTestLoader.discover(str(sources.HOME), pattern=files[name].name)
        if not group.countTestCases():
            raise ValueError(f"no offline tests discovered in {name}")
        tests.addTest(group)
    print(f"Selected offline modules only ({', '.join(names)}). Full contract check still required.",
          file=sys.stderr, flush=True)
    offline_checks.evaluate(tests, jobs)


def command_line():
    parser = argparse.ArgumentParser(description=__doc__, prog="scripts/test_mongodb.sh")
    actions = parser.add_subparsers(dest="action")
    checks = actions.add_parser("check", help="check the specification offline (default)")
    checks.add_argument("--module", action="append", help="only run this offline test module, can be repeated")
    export = actions.add_parser("export", help="publish symbolic histories without a target")
    selection = export.add_mutually_exclusive_group(required=True)
    selection.add_argument("--case", help="canonical JSON for one named history")
    selection.add_argument("--manifest", action="store_true", help="SHA-256 of each canonical history")
    selection.add_argument("--bundle", metavar="DIR", help="write a candidate manifest and matrix in a new directory")
    selection.add_argument("--prerequisites", action="store_true",
                           help="publish separate contracts requiring unavailable deployment preconditions")
    coverage = actions.add_parser("coverage", help="report the source inventory and open work")
    actions.add_parser("driver-review", help="verify and render the driver requirement review")
    views = coverage.add_mutually_exclusive_group()
    views.add_argument("--details", action="store_true")
    views.add_argument("--matrix", action="store_true", help="emit a Markdown snapshot by deployment")
    views.add_argument("--command", help="show field locations and witnesses for this command")
    views.add_argument("--function", help="show the public C prototype, include path and witnesses")
    views.add_argument("--upstream", help="show a pinned unified suite or one case as path.json#0")
    views.add_argument("--operator", help="show syntax examples for a quoted symbol or role and symbol")
    fetch = actions.add_parser("sources", help="re-extract and verify the source inventory")
    fetch.add_argument("--offline", action="store_true", help="use verified cache entries only")
    fetch.add_argument("--write-inventory", action="store_true",
                       help="refresh extracted metadata from locked sources only")
    driver = actions.add_parser("driver", help="build the official C driver only")
    driver.add_argument("--offline", action="store_true")
    driver.add_argument("--encryption", action="store_true", help="build the isolated ClientEncryption driver")
    trace = actions.add_parser("uri-trace", help="recheck disclosure and TXT programs with C tracing enabled")
    trace.add_argument("--offline", action="store_true")
    actions.add_parser("dns-discovery", help="exercise live initial discovery in a loopback-only container")
    model = actions.add_parser("driver-model", help="exercise libmongoc against a local specification peer")
    model.add_argument("--offline", action="store_true")
    private = (*contract.DRIVER_SUITES, *contract.LOCAL_SUITES, "local")
    model.add_argument("--suite", choices=(*private, "all"), default="insert_many")
    model.add_argument("--also-suite", choices=private, action="append", default=[],
                       help="check another complete private suite with the same adapter build")
    model.add_argument("--case", help="one driver-model case")
    v1 = actions.add_parser("core-v1", help="derive the core register or verify a complete reference run")
    v1.add_argument("--report", help="reconcile the full saved MongoDB and C driver report")
    impl = actions.add_parser("implementation-v1", help="verify a saved compatibility layer run against V1")
    impl.add_argument("target", choices=["memory", "durable"])
    impl.add_argument("--report", required=True, help="complete core-v1 implementation report")
    audit = actions.add_parser("reference-report", help="verify complete MongoDB and private driver reports")
    crud = actions.add_parser("crud-report", help="verify a complete CRUD argument report and print paired Markdown")
    crud.add_argument("--report", required=True, help="saved crud-arguments report")
    crud.add_argument("--revision", required=True, help="full source commit for history links")
    timing = actions.add_parser("timings", help="account for overlapping intervals in saved local reports")
    timing.add_argument("--since", help="ISO start with time zone (default 24 hours before the end)")
    timing.add_argument("--until", help="ISO end with time zone (default now)")
    timing.add_argument("--saved-by", help="only include files saved by this ISO timestamp")
    audit.add_argument("--directory", help="report root with mongodb and driver-model subdirectories")
    run = actions.add_parser("run", help="evaluate exactly one target in a temporary directory")
    run.add_argument("target", choices=["memory", "durable", "mongodb"])
    boundaries = actions.add_parser("commit-boundaries", help="interrupt a test coordinator at durable commit stages")
    boundaries.add_argument("--offline", action="store_true")
    for action in (checks, run, boundaries):
        action.add_argument("--check-jobs", type=int, choices=range(1, 9), default=offline_checks.DEFAULT_JOBS,
                            help="workers for offline tests, use 1 for serial diagnostics")
    primary = run.add_argument("--suite", choices=["wire", "core-v1", "catalog", "bulk", "bulk-options", "bulk-upserts",
                                          "bulk-sizes", "bulk-counts", "bulk-pages", "bulk-faults",
                                          "stream-prose", "stream-recovery", "stream-router-faults",
                                          "adaptive-retries",
                                          "transaction-pool",
                                          "transaction-backoff",
                                          "transaction-timeout",
                                          "callback-results",
                                          "vector-helpers",
                                          "handshake-helpers",
                                          "metadata-updates",
                                          "plain-validation",
                                          "router-selection",
                                          "heartbeat-prose",
                                          "sdam-monitors",
                                          "timeout-batches",
                                          "timeout-transactions",
                                          "timeout-gridfs",
                                          "timeout-streams",
                                          "timeout-tailable",
                                          "timeout-key-vault",
                                          "oidc-human",
                                          "trace-client", "trace-fields", "trace-errors", "trace-cursors",
                                          "catalog-deadlines", "read-deadlines", "deadline-options",
                                          "session-deadlines",
                                          "pool-queue",
                                          "pool-lifetime",
                                          "end-session",
                                          "monitor-deadlines",
                                          "socket-deadlines",
                                          "search-helpers",
                                          "pool-logging",
                                          "cmap-programs",
                                          "srv-validators",
                                          "srv-rescans",
                                          "retry-origin",
                                          "selection-waiters",
                                          "establishment-limits",
                                          "scan-cooldown",
                                          "foreground-checks",
                                          "overload-options",
                                          "prewrite-labels",
                                          "service-certificates",
                                          "reply-sections",
                                          "pool-preparation",
                                          "session-identities",
                                          "ocsp-paths",
                                          "ocsp-staples",
                                          "scram-reconnect",
                                          "oidc-files",
                                          "oidc-providers",
                                          "aws-conversation",
                                          "aws-refresh",
                                          "sfp-connectivity",
                                          "retry-deadlines",
                                          "generic-commands",
                                          "dbrefs",
                                          "uuid-binary",
                                          "enumerate-collections",
                                          "enumerate-catalog",
                                          "ocsp",
                                          "scram-negotiation", "monitor-auth",
                                          "secondary-seeds",
                                          "selection-samples",
                                          "max-staleness",
                                          "socks-client",
                                          "timeout-selection",
                                          "timeout-handshakes",
                                          "retry-routers", "retry-sequences", "retry-members", "retry-pool", "retry-cmap",
                                          "retry-clock-faults",
                                          "crud-prose", "crud-prose-faults",
                                          "generated-ids", "insert-validation", "insert-faults",
                                          "name-validation", "namespace-errors", "namespace-router",
                                          "encryption-prose",
                                          "vault-names",
                                          "encryption-options",
                                          "stream-positions", "stream-members", "stream-routed",
                                          "stream-deferred",
                                          "aggregate-stream",
                                          "aggregate", "client", "diagnostics",
                                          "command-directory", "explain",
                                          "vector-storage",
                                          "corpus-storage",
                                          "storage", "stable", "metadata", "capped", "tail", "reads", "cursors",
                                          "cursor-replies", "collation", "numeric-collation", "linguistic-collation",
                                          "collation-catalog",
                                          "collated-indexes",
                                          "bulk-handles", "collection-bulk", "bulk-api",
                                          "published-bulk", "published-examples", "published-reads", "stored-keys",
                                          "identifier-fields", "published-updates",
                                          "bulk-errors", "merge-collision", "silent-hints", "preferred-outputs",
                                          "crud-programs", "crud-arguments",
                                          "api-programs",
                                          "api-ping",
                                          "api-uri",
                                          "handshake-env",
                                          "handshake-agents",
                                          "apm",
                                          "monitored-reads",
                                          "monitored-writes",
                                          "monitored-batches",
                                          "command-logs",
                                          "log-limits",
                                          "discovery-logs", "discovery-callbacks",
                                          "selection-logs",
                                          "ordinary-connection",
                                          "topology-events", "topology-snapshots", "pool-settings", "socket-timeouts",
                                          "heartbeat-modes",
                                          "topology-logs",
                                          "monitor-recovery", "pool-events", "failpoints", "server-faults", "router-faults",
                                          "discovery-faults", "pool-faults", "driver-helpers",
                                          "primary-change",
                                          "runner-programs", "runner-crud", "transaction-catalog",
                                          "output", "merge", "crud-options", "index-options", "index-conditions",
                                          "collection-api",
                                          "views", "facet", "buckets", "array-expressions", "joins",
                                          "distinct-values", "projection-indexes", "compound-unique", "element-projection",
                                          "calendar-grids",
                                          *contract.AGGREGATE_FAMILIES, "windows", "operator-constraints", "find-constraints",
                                          "pipeline-constraints", "date-constraints",
                                          "roles", "users", "secure", "operation-access", "locks", "backup-barriers",
                                          "interrupt", "cache", "query-settings", "concern", "write-concern-options",
                                          "concern-helpers",
                                          "named-concerns", "routed-concerns",
                                          "concern-rejections", "command-admission", "defaults", "default-propagation",
                                          "monitored-admin",
                                          "monitored-replica",
                                          "monitored-router",
                                          "default-admission", "replica",
                                          "api-continuations", "api-commands", "operational-options",
                                          "required-api",
                                          "api-exclusions", "reply-fields", "reply-conditions",
                                          "read-admission", "applied-concerns",
                                          "session-reuse", "session-buffer", "session-read-prefs",
                                          "session-routers", "session-gossip", "session-heartbeats",
                                          "session-fork", "session-methods", "session-commands",
                                          "session-catalog", "session-namespaces", "session-atomic",
                                          "session-gridfs", "session-watch", "session-bulk", "session-checkout",
                                          "session-support", "session-cleanup", "session-prose",
                                          "topology", "forced-stepdown", "oplog", "sessions", "session-access",
                                          "secondary-reconfiguration",
                                          "write-block", "profiling", *(m.SUITE for m in contract.OPTION_TYPES.values()),
                                          *(m.SUITE for m in contract.API_OPTIONS),
                                          "builtin-roles", "cursor-roles",
                                          "qualified-roles", "router-user-cache",
                                          "cluster-parameters", "read-limits", "router", "placement", "ranges",
                                          "refinement",
                                          "redistribution", "reshard-control", "reshard-clock", "unsharding",
                                          "reshard-decisions",
                                          "routing-admin",
                                          "sample-plans",
                                          "transactions", "commit-programs", "transaction-writes", "transaction-faults",
                                          "callbacks", "retry", "snapshot", "concern-errors", "write-retries",
                                          "backpressure", "transaction-overload",
                                          "snapshot-programs", "snapshot-errors",
                                          "causal", "causal-programs", "streams", "stream-restart", "cross-rename",
                                          "watch-programs",
                                          "split-events",
                                          "bson-decimal", "schema", "text-search",
                                          "map-reduce",
                                          "scripting", "no-scripting",
                                          "proximity",
                                          "regions",
                                          "search-indexes",
                                          "search-stages",
                                          "cluster-catalog",
                                          "session-store",
                                          "query-analyzer",
                                          "query-stats",
                                          "driver-operators",
                                          "maintenance",
                                          "index-quorum",
                                          "live-quorum",
                                          "index-progress",
                                          "voter-maintenance", "replica-options",
                                          "voter-sync",
                                          "grid-prose",
                                          "gridfs", "grid-ids", "grid-retries", "grid-copy", "grid-files", "grid-edits",
                                          "grid-streams", "grid-saves", "grid-partial", "grid-blocks",
                                          "grid-rejection", "grid-abort",
                                          "grid-catalog", "grid-numbers",
                                          "grid-clock",
                                          "node-admin",
                                          "log-rotation",
                                          "log-diagnostics",
                                          "log-comments",
                                          "certificates",
                                          "shutdown",
                                          "audit",
                                          "time-series",
                                          "clustered", "collection-management",
                                          "wildcards",
                                          "owners", "shard-transactions", "shard-transaction-recovery",
                                          "shard-statistics", "transaction-lookup", "shard-admission", "shard-quantiles",
                                          "shard-samples",
                                          "transfer-loss", "transfer-handoff", "transfer-clients",
                                          "transfer-restart", "transfer-member-restart",
                                          "collection-move", "move-recovery", "partitions", "partition-loss", "metadata-indexes",
                                          "partition-batches", "intervals", "partition-growth", "partition-moves",
                                          "partition-drain", "partition-pause", "partition-cleanup", "partition-admission",
                                          "partition-indexes", "owner-indexes", "index-removal",
                                          "index-cleanup", "index-outage", "cursor-outage", "cursor-outage-client",
                                          "partition-distribution",
                                          "partition-atomic", "partition-results",
                                          "owner-changes", "dedicated-config", "dedicated-load", "dedicated-ranges",
                                          "dedicated-auto", "deletion-tasks", "dedicated-writes", "jumbo",
                                          "exhaust",
                                          "boundaries",
                                          "descriptions",
                                          "driver-settings", "modify-options", "session-options",
                                          "legacy-handshake",
                                          "compression",
                                          "compression-client",
                                          "compression-ping",
                                          "compression-negotiation",
                                          "message-sections",
                                          "message-inputs",
                                          "status-options",
                                          "identity-options",
                                          "index-conversion",
                                          "restricted-admin",
                                          "forwarded-options",
                                          "session-context",
                                          "search-service",
                                          "query-stats-live",
                                          "index-forms",
                                          "snapshot-cursors",
                                          "analysis-workload",
                                          "database-sizes",
                                          "shared-arguments",
                                          "participant-options",
                                          "placement-versions",
                                          "split-aggregates",
                                          "bucket-rewrites",
                                          "supplied-upserts",
                                          "version-phases",
                                          "shard-streams", "routed-stream-restart", "stream-sharding",
                                          "external-pipes",
                                          "resharding-fields",
                                          "shard-fields", "declaration-placement",
                                          "aliases",
                                          "applier-tasks",
                                          "migration-fields",
                                          "retry-receipts",
                                          "prepared",
                                          "child-sessions", "declaration-transactions",
                                          "exchange",
                                          "cursor-metrics",
                                          "index-replies",
                                          "request-metadata",
                                          "preference-tags",
                                          "hello-fields",
                                          "legacy-fields",
                                          "scan-resume",
                                          "empty-timestamps",
                                          "role-resources",
                                          "storage-statistics",
                                          "catalog-declarations",
                                          "catalog-storage", "declaration-storage",
                                          "encrypted-crud",
                                          "encrypted-catalog",
                                          "oplog-replay",
                                          "collection-guards", "statement-numbers",
                                          "shard-analysis", "shard-analysis-command",
                                          "address-rules",
                                          "internal-info",
                                          "x509", "x509-resources",
                                          "logout",
                                          "encrypted-metadata",
                                          "router-options", "router-transactions", "two-routers", "pinning",
                                          "transaction-selection", "distinct-priming", "monitor-progress",
                                          "transaction-defaults",
                                          "transaction-rejections",
                                          "router-recovery", "database-api", "client-lifetime", "client-errors",
                                          "inspection",
                                          "renames",
                                          "engine-options",
                                          "ttl-removal",
                                          "series-routing",
                                          "voters",
                                          "primary-catchup", "sync-chaining", "routed-lag",
                                          "record-replication",
                                          "await-commit", "partition-source",
                                          "member-discovery", "initial-sync", "reshard-recovery", "retry-timeouts",
                                          "backup-refinement",
                                          "preset-resharding",
                                          "authenticated-retries",
                                          "authentication-monitoring",
                                          "balanced-endpoints",
                                          "balanced-pools",
                                          "balanced-logging",
                                          "key-vault",
                                          "oidc-protocol",
                                          "queryable",
                                          "query-samples",
                                          "sample-markers",
                                          "image-expiry", "projection", "date-updates", "write-paths",
                                          "bitwise", "settings", "fast", "all"],
                     default="all")
    if len(set(primary.choices)) != len(primary.choices):
        raise ValueError("duplicate MongoDB suite name")
    run.add_argument("--also-suite", choices=primary.choices, action="append", default=[],
                     help="another complete MongoDB suite after the same offline checks, repeatable")
    run.add_argument("--case", help="run one named history")
    run.add_argument("--audit-report", action="store_true",
                     help="replay each complete MongoDB report against the parent's checked specification")
    run.add_argument("--offline", action="store_true")
    return parser


def selections(args):
    names = [args.suite, *args.also_suite]
    if args.audit_report and (args.case is not None or args.target != "mongodb"):
        raise ValueError("--audit-report requires complete MongoDB suites")
    if args.also_suite and (args.case is not None or args.target != "mongodb"):
        raise ValueError("--also-suite requires complete MongoDB suites")
    if len(set(names)) != len(names):
        raise ValueError("duplicate MongoDB suite")
    return names


def run_selections(args, names, checked):
    """Reuse only the frozen compilation and offline checks, never a live target or a report."""
    import run
    if args.audit_report:
        import reference_report
        hashes = contract_export.verify(contract_export.models(), complete=True)
    status = 0
    for name in names:
        current = argparse.Namespace(**{**vars(args), "suite": name, "also_suite": []})
        # A fresh process per suite inherits the checked plan cache. A worker
        # exception interrupts the batch. Only recorded verdicts may continue.
        print(f"Running MongoDB suite {name}", flush=True)
        with ProcessPoolExecutor(max_workers=1, mp_context=multiprocessing.get_context("fork")) as worker:
            if args.audit_report:
                code, path = worker.submit(run.evaluate, current, checked, return_path=True).result()
            else:
                code = worker.submit(run.evaluate, current, checked).result()
        if code not in (0, 1, 3):
            raise RuntimeError("missing MongoDB suite verdict")
        if args.audit_report:
            verdict = reference_report.replay(path, name, checked, args.offline_checks, hashes, code)
            print(f"Replayed {name} ({verdict})", flush=True)
        if code == 1 or not status:
            status = code
    if status:
        raise SystemExit(status)


def main():
    args = command_line().parse_args()
    if args.action == "sources":
        sources.inventory(args.offline, args.write_inventory)
    elif args.action == "driver-review":
        import driver_review
        sources.verify_inventory()
        print(driver_review.render(driver_review.load(contract.rulebook())))
    elif args.action == "crud-report":
        import crud_report
        print(crud_report.render(args.report, args.revision))
    elif args.action == "timings":
        import run_times
        print(json.dumps(run_times.report(sources.CACHE / "reports", args.since, args.until, args.saved_by),
                         indent=2))
    elif args.action == "export":
        if args.prerequisites:
            import prerequisites
            sys.stdout.buffer.write(prerequisites.export())
        elif args.manifest:
            sys.stdout.write(contract_export.manifest(contract_export.hashes(contract_export.models())))
        elif args.bundle is not None:
            contract_export.bundle(args.bundle, parallel=offline_checks.DEFAULT_JOBS > 1)
        else:
            sys.stdout.buffer.write(contract_export.line(contract_export.selected(args.case)))
    elif args.action == "coverage":
        if args.upstream is not None:
            import unified
            import obligations
            sources.verify_inventory()
            programs = sources.rows("unified")
            entries = sources.rows("assertions")
            obligations.summarize(programs, entries)
            sites = {(e["suite"], e["testIndex"]): e["sites"] for e in entries}
            rows = unified.lookup(args.upstream, programs, sources.C_DRIVER)
            for row in rows:
                row["assertions"] = sites[row["suite"], row["testIndex"]]
            print(json.dumps(rows, indent=2))
            return
        report = contract.coverage(args.details or args.matrix or args.operator is not None
                                   or args.function is not None, args.command)
        if args.function is not None:
            functions = report["matrix"]["publicFunctions"]
            if args.function not in functions:
                raise ValueError("no matching public function declaration")
            report = functions[args.function]
        if args.operator is not None:
            report = {key: row for key, row in report["operatorUsage"].items()
                      if args.operator in (key, key.split()[1])}
            if not report:
                raise ValueError("unknown operator or role. Use a quoted name such as '$sum'")
        if args.matrix:
            print("\n".join(contract.matrix.markdown(report)).rstrip())
        else:
            print(json.dumps(report, indent=2))
    elif args.action == "driver":
        import build_driver
        if args.encryption:
            import vault_build
            result = vault_build.build(args.offline)
            result["declarations"] = build_driver.audit(vault_build.PREFIX, vault_build.env())
            print(json.dumps(result, indent=2))
        else:
            build_driver.build(args.offline)
            print(json.dumps(build_driver.audit(), indent=2))
    elif args.action == "implementation-v1":
        import implementation_v1
        implementation_v1.main(args.report, args.target)
    elif args.action == "core-v1":
        import core_v1
        core_v1.main(args.report)
    elif args.action == "reference-report":
        import reference_report
        print(json.dumps(reference_report.publish(args.directory), indent=2, sort_keys=True))
    elif args.action == "dns-discovery":
        import dns_validation
        print(json.dumps(dns_validation.replay(), sort_keys=True, indent=2))
    elif args.action == "uri-trace":
        import uri_trace
        print(json.dumps(uri_trace.replay(args.offline), sort_keys=True))
    elif args.action == "driver-model":
        import driver_model
        driver_model.run(args)
    elif args.action in ("run", "commit-boundaries"):
        names = selections(args) if args.action == "run" else []
        before = contract.contract_id(), contract.harness_id()
        args.offline_checks = check(args.check_jobs)
        if before != (contract.contract_id(), contract.harness_id()):
            raise RuntimeError("specification or harness changed during the offline check")
        if len(names) > 1 or (names and args.audit_report):
            return run_selections(args, names, before)
        if args.action == "commit-boundaries":
            import commit_boundaries as runner
        else:
            import run as runner
        runner.run(args)
    elif args.action == "check" and args.module:
        check_modules(args.module, args.check_jobs)
    else:
        check(getattr(args, "check_jobs", offline_checks.DEFAULT_JOBS))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, RuntimeError) as error:
        sys.exit(str(error))
