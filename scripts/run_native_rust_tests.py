#!/usr/bin/env python3
"""Discover native Rust tests once, then run each case in a fresh process.

Some cases deliberately poison process-wide state or negotiate incompatible
limits. Only separate processes can run concurrently.

--plan checks full discovery against scripts/ci/native-cases.tsv. Without it,
run all requested cases in the chosen build. Set MAKO_TEST_TMPDIR to a tmpfs
or disk directory and MAKO_TEST_TMPFS_MIB to the shared memory budget in MiB.
"""

import argparse
from collections import Counter, deque
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import ExitStack
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from process_groups import adopt_children, kill_group, reap_group


# Key on Cargo target and exact libtest name, independent of profile and hash.
SERIAL = {
    # Explicit elapsed-time checks and short admission / discovery budgets.
    ("mako_runtime", "rpc::tests::connection_contention_respects_the_call_deadline"),
    ("mako_runtime", "rpc::tests::discovery_timeout_cannot_cancel_an_in_flight_mutation"),
    ("mako_runtime", "rpc::tests::discovery_timeout_does_not_wait_for_an_unrelated_connect_on_cleanup"),
    ("mako_runtime", "rpc::tests::timed_out_decision_is_unknown_and_pending_call_is_cancelled"),
    ("mako_runtime", "admin::tests::lost_reply_never_reports_clean_abort_or_rebases"),
    ("mako_runtime", "log::handoff_tests::a_history_pause_is_not_an_authority_handoff"),
    ("mako_runtime", "log::handoff_tests::authority_reports_handoff_while_the_first_add_drains_a_transaction"),
    ("mako_runtime", "log::handoff_tests::authority_waits_for_the_history_proposal_within_its_deadline"),
    ("mako_runtime", "log::handoff_tests::checkpoint_holding_the_log_expires_first_add_without_submitting"),
    ("mako_runtime", "log::handoff_tests::first_add_can_time_out_during_replay_and_finish_once"),
    ("mako_runtime", "log::handoff_tests::published_status_includes_both_fences_without_waiting_for_apply"),
    ("mako_runtime", "log::handoff_tests::shutdown_interrupts_a_history_proposal_waiting_for_apply"),
    ("mako_runtime", "log::handoff_tests::shutdown_interrupts_an_expiry_proposal_waiting_for_apply"),
    ("mako_runtime", "log::handoff_tests::slow_raft_authority_does_not_hold_coordinator_admission"),
    ("mako_runtime", "log::startup::failed_listener_cannot_start_cleanup_before_serving"),
    ("mako_runtime", "log::startup::failed_listener_waits_for_replica_table_worker"),
    ("mako_rocksdb", "runtime::tests::membership_deadline_covers_health_and_final_status_during_a_disk_stall"),
    ("gateway_protocol", "cases::session_open_discovery_and_delivery_share_one_gateway_deadline"),
    ("gateway_protocol", "discovery_does_not_multiply_its_timeout_by_the_number_of_seeds"),
    ("gateway_protocol", "discovery_reserves_time_for_the_next_seed_and_checks_the_proof_identity"),
    ("growth", "handoff_waits_for_existing_transactions_and_respects_deadlines"),
    ("rebuild", "first_history_tick_with_idle_transactions_does_not_pause_new_clients"),
    # Observe the state on either side of the worker or reservation timeout.
    ("rebuild", "ordered_cutoff_allows_a_slow_worker_past_five_seconds"),
    ("rebuild", "stranded_reservation_requires_replay_of_the_same_committed_cutoff"),
    ("rebuild", "stranded_checkpoint_replays_the_installed_image_before_serving_reads"),
    # Exercise real timers and contact expiry.
    ("group", "the_group_timer_expires_idle_sessions_in_the_right_database"),
    ("growth", "learner_and_isolated_leader_stop_reporting_healthy_after_contact_expires"),
    ("mako_runtime", "node::cold_flush_requires_a_new_cutoff_and_idle_polls_do_not_grow_the_log"),
    ("native", "a_positive_window_advances_after_an_idle_snapshot_expires"),
    ("native", "history_expiry_revokes_buffered_iterators_and_idle_snapshots"),
    ("native", "sharded_history::remote_expiry_revokes_buffers_and_drop_releases_both_pins"),
    ("rebuild", "a_bound_idle_runtime_attempt_neither_renews_nor_holds_cleanup_past_expiry"),
    ("rebuild", "historical_begin_checks_the_owner_and_expires_while_the_handle_is_idle"),
    ("rebuild", "history_waits_for_an_idle_transaction_without_repeatedly_pausing_the_shard"),
    ("rebuild", "runtime_attempt_cannot_keep_reading_or_block_cleanup_past_lease_expiry"),
    ("rebuild", "runtime_snapshot_rechecks_lease_on_receiving_a_slow_reply"),
    ("rebuild", "zero_window_waits_for_the_local_install_after_completion"),
    ("rocks_local", "sessions::timer_expires_an_abandoned_session_without_client_traffic"),
    ("rocks_replication", "contract::discovery_requires_fresh_authority_and_status_expires_without_contact"),
    # These models have their own 20 s wall-clock watchdog including teardown.
    ("model_growth", "grow_replace_and_restart"),
    ("model_history", "retained_versions"),
    ("model_sessions", "numbers_survive_reconnect"),
    ("model_starting", "start_and_recover"),
    # Process trees over 350 MiB, or over 200 threads across two Raft groups.
    ("native", "large_values::direct_adoption_boundaries_atomicity_and_native_reopen"),
    ("native", "large_values::local_log_large_value_survives_process_kill"),
    ("native", "large_values::maximum_native_value_migrates_and_scans_both_directions"),
    ("native", "large_values::maximum_value_replicates_and_survives_leader_loss"),
    ("native", "large_values::raft_log_large_value_survives_process_kill"),
    ("native", "rocks_raw_iterator_pages_large_ranges_and_values"),
    ("durable_migration", "replicated_rocks_migration_recovers_control_after_both_leaders_fail"),
    ("durable_migration", "replicated_rocks_migration_resumes_copy_and_saved_commit_after_leader_crashes"),
    # Saturate admission or run continuous writers during timed promotions.
    ("admin_production", "metrics_remain_available_under_overload_and_shutdown_rejects_queued_mutations"),
    ("growth", "adopted_rows_grow_during_writes_and_survive_founder_loss"),
    ("growth", "every_version_and_commit_time_matches_after_growth_failover_and_reopen"),
    ("growth", "plain_open_keeps_live_limits_and_waits_for_each_promotion_during_growth_to_five"),
    ("growth", "singleton_grows_during_writes_and_survives_founder_loss"),
    ("native", "promotion::promote_during_continuous_small_writes"),
    ("native", "promotion::promote_during_continuous_megabyte_writes"),
    ("native", "zero_window_releases_history_under_overlapping_writers"),
    ("rocks_replication", "contract::sessions::a_leader_which_is_replaced_during_session_work_stays_usable"),
}


@dataclass(frozen=True)
class Case:
    executable: str
    directory: str
    target: str
    name: str

    @property
    def key(self):
        return f"{self.target}::{self.name}"

    def __str__(self):
        return f"{Path(self.executable).name}::{self.name}"


PLANS = ("debug", "release", "regular", "hooks")
INVENTORY = Path(__file__).resolve().parent / "ci/native-cases.tsv"
STORAGE = {"tmpfs", "large", "disk-crash", "disk-lock", "disk-sync", "disk-wal", "disk-link"}


@dataclass(frozen=True)
class Policy:
    available: set
    run: set
    storage: str


def read_inventory(path):
    """Each independent gate must retain its entire union of discovered names."""
    rows = path.read_text().splitlines()
    if not rows or rows[0] != "case\tavailable\trun\tstorage\trelease reason\thooks repeat reason":
        raise ValueError(f"{path}: invalid inventory header")
    policies = {}
    for number, row in enumerate(rows[1:], 2):
        key, builds, keep, storage, release, hooks = row.split("\t")
        available, run = set(builds.split(",")), set(keep.split(","))
        # Debug and regular are the base runs. Hooks also discovers unique
        # cases, including the required quorum and session integration tests.
        required = available & {"debug", "regular"}
        if "regular" not in available:
            required |= available & {"hooks"}
        if "debug" not in available:
            required |= available & {"release"}
        if (key in policies or "::" not in key or storage not in STORAGE
                or not required <= run <= available <= set(PLANS)
                or len(available) != len(builds.split(",")) or len(run) != len(keep.split(","))
                or not release.strip() or not hooks.strip()
                or (release != "-") != ("release" in run)
                or (hooks != "-") != ({"regular", "hooks"} <= run)):
            raise ValueError(f"{path}:{number}: invalid or duplicate case policy for {key}")
        policies[key] = Policy(available, run, storage)
    return policies


def select_plan(cases, policies, plan):
    expected = {key for key, policy in policies.items() if plan in policy.available}
    found = Counter(case.key for case in cases)
    duplicates = sorted(key for key, count in found.items() if count > 1)
    if duplicates or found.keys() != expected:
        raise ValueError(f"{plan} inventory mismatch: missing {sorted(expected - found.keys())}, "
                         f"unexpected {sorted(found.keys() - expected)}, duplicates {duplicates}")
    selected = [case for case in cases if plan in policies[case.key].run]
    print(f"native Rust {plan}: discovered {len(cases)}, selected {len(selected)}", file=sys.stderr)
    return selected


MIB = 1024 * 1024


def filesystem(path):
    if not path.is_dir() or not os.access(path, os.W_OK | os.X_OK):
        return None
    result = subprocess.run(["stat", "-f", "-c", "%T", "--", str(path)],
                            text=True, capture_output=True)
    return result.stdout.strip() if result.returncode == 0 else None


def allocated_bytes(root):
    """Sample blocks charged to our own files, counting hard links only once."""
    seen = set()
    total = 0
    for parent, _, files in os.walk(root):
        for name in files:
            try:
                info = os.lstat(os.path.join(parent, name))
            except FileNotFoundError:  # RocksDB renamed or removed a live file.
                continue
            if info.st_ino not in seen:
                seen.add(info.st_ino)
                total += info.st_blocks * 512
    return total


class TestData:
    """Main-thread admission and cleanup for the entire fresh-process run."""

    def __init__(self, environment, policies):
        self.policies = policies
        self.limit = int(environment.get("MAKO_TEST_TMPFS_MIB", "5120")) * MIB
        if not 0 <= self.limit <= 6_000_000_000:
            raise ValueError("MAKO_TEST_TMPFS_MIB must be between 0 and 5722")
        requested = environment.get("MAKO_TEST_TMPDIR")
        preferred = Path(requested or "/dev/shm").resolve()
        kind = filesystem(preferred)
        self.mount = None
        self.ram = None
        self.unavailable = None
        if requested and kind and kind not in {"tmpfs", "ramfs"}:
            # An explicit disk path requests an all-disk run.
            self.disk = preferred
        else:
            for path in (Path(environment.get("TMPDIR") or "/tmp").resolve(), Path("/var/tmp")):
                if filesystem(path) not in {None, "tmpfs", "ramfs"}:
                    self.disk = path
                    break
            else:
                raise ValueError("set TMPDIR to writable disk storage for durability tests")
            if kind != "tmpfs":
                self.unavailable = f"{preferred} missing, unwritable or not tmpfs"
            elif not self.limit:
                self.unavailable = "MAKO_TEST_TMPFS_MIB=0"
            else:
                self.mount = preferred
        self.active = {}
        self.reserved = self.peak_reserved = self.peak = 0
        self.counts = Counter()
        self.warnings = set()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        # On interruption the pool has already joined its workers. Even a
        # failed diagnostic copy must not strand another case's database.
        with ExitStack() as cleanup:
            if self.ram:
                cleanup.callback(self.ram.rmdir)
            for case in self.active:
                cleanup.callback(self.finish, case, failed=True)
        print(f"native test data: tmpfs={self.counts['tmpfs']} disk={self.counts['disk']} "
              f"fallback={self.counts['fallback']} sampled_peak_bytes={self.peak} "
              f"peak_reserved_MiB={self.peak_reserved // MIB} limit_MiB={self.limit // MIB} "
              f"tmpfs_dir={self.mount} disk_dir={self.disk}", file=sys.stderr)

    def sample(self):
        if self.reserved:
            self.peak = max(self.peak, allocated_bytes(self.ram))
            if self.peak > self.limit:
                raise RuntimeError("native test data exceeded the tmpfs budget")

    def fallback(self, reason):
        self.counts["fallback"] += 1
        if reason not in self.warnings:
            print(f"native test data: {reason}, using disk at {self.disk}", file=sys.stderr)
            self.warnings.add(reason)

    def start(self, case):
        policy = self.policies.get(case.key)
        # Unreviewed ad hoc tests and specialist gates stay on disk.
        size = 0
        if policy and not policy.storage.startswith("disk-"):
            size = (1536 if policy.storage == "large" else 512) * MIB
        if size and self.mount:
            try:
                if not self.ram:
                    # Only claim the budget for a run that needs it. Never
                    # inspect or remove another runner's directory.
                    root = self.mount / f"mako-native-{os.getuid()}"
                    root.mkdir(mode=0o700)
                    self.ram = root
                fs = os.statvfs(self.ram)
                # Leave room for other users. Even a case whose database has
                # not been created yet holds its full reservation.
                if self.reserved + size > self.limit:
                    self.fallback("tmpfs reservation limit")
                elif fs.f_bavail * fs.f_frsize < self.reserved + size + 256 * MIB:
                    self.fallback("insufficient free tmpfs space")
                else:
                    tmp = tempfile.TemporaryDirectory(dir=self.ram)
                    self.active[case] = tmp, size
                    self.reserved += size
                    self.peak_reserved = max(self.peak_reserved, self.reserved)
                    self.counts["tmpfs"] += 1
                    return tmp.name
            except OSError as error:
                self.fallback(str(error))
        elif size and self.unavailable:
            self.fallback(self.unavailable)
        tmp = tempfile.TemporaryDirectory(dir=self.disk)
        self.active[case] = tmp, 0
        self.counts["disk"] += 1
        return tmp.name

    def finish(self, case, failed=False):
        tmp, size = self.active.pop(case)
        try:
            if failed:
                saved = None
                for parent, _, files in os.walk(tmp.name):
                    for name in files:
                        path = Path(parent, name)
                        if path.suffix not in {".log", ".toml", ".json", ".yaml", ".yml", ".conf"}:
                            continue
                        if path.is_symlink() or not path.is_file() or (path.suffix == ".log" and path.stem.isdigit()):
                            continue
                        if saved is None:
                            saved = Path(tempfile.mkdtemp(prefix="mako-failure-", dir=self.disk))
                            print(f"{case}: failed case logs and configuration in {saved}", file=sys.stderr)
                        dest = saved / path.relative_to(tmp.name)
                        dest.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copy2(path, dest)
        finally:
            tmp.cleanup()
            self.reserved -= size


def stop_case(process, own_group):
    if own_group:
        kill_group(process)
    else:
        process.kill()


def collect(process, deadline, timeout, own_group):
    """Keep both streams private, even if a case or one of its children hangs."""
    try:
        with process:
            try:
                stdout, stderr = process.communicate(timeout=max(0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired as error:
                stop_case(process, own_group)
                # A grandchild holding a pipe must not extend the deadline.
                stdout = (error.stdout or b"").decode(errors="replace")
                stderr = (error.stderr or b"").decode(errors="replace")
                return f"timed out after {timeout}s", stdout, stderr
        if process.returncode:
            return f"exit {process.returncode}", stdout, stderr
        # An exact filter matching zero tests also exits successfully. Use
        # the outer harness summary, even for fixtures with nested libtests.
        summaries = re.findall(r"^test result: (.+? ignored)\b", stdout, re.MULTILINE)
        if not summaries or summaries[-1] != "ok. 1 passed; 0 failed; 0 ignored":
            return "test did not run", stdout, stderr
        return None, stdout, stderr
    finally:
        if own_group:
            reap_group(process)


def run_cases(cases, jobs, timeout, environment, failures, data):
    # The main thread owns launches and prints whole cases. At most 'jobs'
    # processes exist, and only a running process is charged for its timeout.
    pending = deque(cases)
    active = {}
    passed = 0
    # qualify_manager.py owns the entire production process group and
    # kills it on its outer deadline. Its fixtures must stay in that group.
    own_group = "MAKO_REQUIRE_PRODUCTION" not in environment
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        try:
            while pending or active:
                while pending and len(active) < jobs:
                    case = pending.popleft()
                    directory = data.start(case)
                    try:
                        process = subprocess.Popen(
                            [case.executable, case.name, "--exact", "--include-ignored", "--test-threads=1"],
                            cwd=case.directory, env={**environment, "TMPDIR": directory}, start_new_session=own_group,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace")
                    except OSError as error:
                        data.finish(case)
                        failures.append(f"{case}: {error}")
                        continue
                    deadline = time.monotonic() + timeout
                    active[pool.submit(collect, process, deadline, timeout, own_group)] = (case, process)
                if not active:
                    break
                completed = wait(active, timeout=0.1 if data.reserved else None, return_when=FIRST_COMPLETED)
                data.sample()
                for done in completed.done:
                    case, _ = active.pop(done)
                    reason, stdout, stderr = done.result()
                    if reason:
                        failures.append(f"{case}: {reason}")
                        print(f"FAIL {case}: {reason}\n{stdout}{stderr}", file=sys.stderr, flush=True)
                    data.finish(case, failed=bool(reason))
                    if not reason:
                        # Surface partial skips while keeping other output private.
                        for notice in re.findall(r"^SKIP .+", stderr, re.MULTILINE):
                            print(f"{case}: {notice}", file=sys.stderr, flush=True)
                        print(f"PASS {case}", flush=True)
                        passed += 1
        finally:
            for _, process in active.values():
                if process.returncode is None:
                    stop_case(process, own_group)
    return passed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--package", action="append", required=True)
    parser.add_argument("--features")
    parser.add_argument("--test", action="append", default=[])
    parser.add_argument("--case", action="append", default=[], help="exact case name; repeat to select cases")
    parser.add_argument("--require-case", action="append", nargs=2, default=[], metavar=("TARGET", "NAME"),
                        help="require an integration test in the inventory without filtering other tests")
    parser.add_argument("--jobs", type=int, help="maximum concurrent cases (default: 4 for the RocksDB "
                        "replication suites, 1 for other suites)")
    parser.add_argument("--lib", action="store_true")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--plan", choices=PLANS, help="verify an entire gate inventory before selecting cases")
    parser.add_argument("--timeout", type=int, default=180)
    args = parser.parse_args()
    features = {f.rsplit("/", 1)[-1] for f in re.split(r"[,\s]+", args.features or "")}
    if args.plan:
        if args.case or args.test or args.lib:
            parser.error("--plan requires full discovery without --case, --test or --lib")
        if (args.plan == "release") != args.release or (args.plan == "hooks") != ("test-hooks" in features):
            parser.error("--plan does not match the build profile or test hooks")
    try:
        policies = read_inventory(INVENTORY)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    if args.jobs is None:
        # Keep unrelated Masstree, workload and release gates at their
        # original concurrency. Cargo's build jobs are a separate budget.
        replication = (not args.release and set(args.package) <= {"mako-runtime", "mako-rocksdb"}
                       and "rocksdb-engine" in features)
        args.jobs = 4 if replication else 1
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    command = [args.cargo, "test", "--locked", "--manifest-path", args.manifest,
               "--no-run", "--message-format=json"]
    for package in args.package:
        command.extend(["-p", package])
    if args.features:
        command.extend(["--features", args.features])
    for test in args.test:
        command.extend(["--test", test])
    if args.lib:
        command.append("--lib")
    if args.release:
        command.append("--release")
    built = subprocess.run(command, stdout=subprocess.PIPE, text=True, check=False)
    executables = {}
    environment = os.environ.copy()
    for line in built.stdout.splitlines():
        event = json.loads(line)
        if event.get("reason") == "compiler-message":
            print(event["message"].get("rendered", ""), end="", file=sys.stderr)
        if (event.get("reason") == "compiler-artifact" and event.get("executable")
                and "bin" in event["target"]["kind"] and not event.get("profile", {}).get("test")):
            environment[f'CARGO_BIN_EXE_{event["target"]["name"]}'] = event["executable"]
        if event.get("reason") == "compiler-artifact" and event.get("profile", {}).get("test"):
            executable = event.get("executable")
            if executable:
                executables[executable] = (str(Path(event["manifest_path"]).parent), event["target"])
    if built.returncode:
        return built.returncode
    failures = []
    cases = []
    integration = set()
    for executable, (directory, target) in sorted(executables.items()):
        try:
            listing = subprocess.check_output([executable, "--list", "--format", "terse"],
                                              cwd=directory, text=True, timeout=args.timeout)
        except (OSError, subprocess.SubprocessError) as error:
            failures.append(f"{executable}: cannot list tests: {error}")
            continue
        for line in listing.splitlines():
            if line.endswith(": test"):
                name = line.removesuffix(": test")
                if not args.case or name in args.case:
                    cases.append(Case(executable, directory, target["name"], name))
                    if "test" in target["kind"]:
                        integration.add((target["name"], name))
    if args.plan:
        try:
            cases = select_plan(cases, policies, args.plan)
        except ValueError as error:
            failures.append(str(error))
            cases = []
    missing = set(args.case) - {case.name for case in cases}
    if missing:
        failures.append(f"requested cases not found: {sorted(missing)}")
    selected = integration & {(case.target, case.name) for case in cases}
    for target, name in sorted({tuple(pair) for pair in args.require_case} - selected):
        failures.append(f"required case not found: {target}::{name}")
    if not cases:
        failures.append("Cargo produced no runnable native tests")

    parallel, serial = [], []
    for case in cases:
        alone = (case.target, case.name) in SERIAL
        (serial if alone and args.jobs > 1 else parallel).append(case)
    try:
        with TestData(environment, policies) as data:
            passed = run_cases(parallel, args.jobs, args.timeout, environment, failures, data)
            passed += run_cases(serial, 1, args.timeout, environment, failures, data)
    except (OSError, ValueError, RuntimeError) as error:
        print(f"native Rust tests: {error}", file=sys.stderr)
        return 1
    if failures:
        print(f"native Rust tests: {passed} passed, {len(failures)} failures:", file=sys.stderr)
        for failure in sorted(failures):
            print(f"  {failure}", file=sys.stderr)
        return 1
    print(f"native Rust tests: {passed} passed in fresh processes")
    return 0


if __name__ == "__main__":
    def terminate(signum, frame):
        raise SystemExit(f"native tests interrupted by {signal.Signals(signum).name}")

    signal.signal(signal.SIGTERM, terminate)
    if sys.platform == "linux" and "MAKO_REQUIRE_PRODUCTION" not in os.environ:
        adopt_children()
    sys.exit(main())
