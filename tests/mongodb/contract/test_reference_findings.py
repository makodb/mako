"""The source index must not assign conclusions to missing observations."""

from copy import deepcopy
import hashlib
import json
import unittest
from unittest.mock import patch

import reference_findings as findings


def rule(key, **extra):
    return {"id": key, "obligation": "finite rule", "evidence": ["manual/file.txt#L1"], **extra}


def digest(value):
    return hashlib.sha256(value).hexdigest()


class Findings(unittest.TestCase):
    def test_later_driver_and_bucket_topics(self):
        rows = (
            ("client.oid_fork", "ObjectId process bytes after fork"),
            ("client.list_collections_capped", "Capped filter in collection name enumeration"),
            ("client.list_collections_pages", "Comments on listCollections continuation"),
            ("client.concern_reader", "Empty per-call read concern"),
            ("client.concern_read_reset", "Resetting inherited read concern"),
            ("bucket.chain", "Consecutive preferred bucket intervals"),
            ("client.bucket_chain", "Consecutive preferred bucket intervals"),
        )
        registry = {key: rule(key) for key, _ in rows}
        registry["wire.body"] = rule("wire.body")
        for key, title in rows:
            self.assertEqual(findings.classify("case", [key, "wire.body"], registry), (title, [key]))
        self.assertEqual(findings.classify("case", ["wire.body"], registry)[0], "Needs classification")

    def setUp(self):
        registry = [rule("sample.fraction"), rule("public", publishedAgainst="sample.fraction"),
                    rule("client.socket_accept_ms"), rule("client.exhaust_flag")]
        ledger = {"decisions": {"sample.fraction": {"kind": "interpretation", "reason": "two readings",
                                                    "related": ["public"]}}}
        self.files = {
            "rules.json": ("[\n" + ",\n".join("  " + json.dumps(r) for r in registry) + "\n]\n").encode(),
            "reviews.json": json.dumps(ledger, indent=2).encode(),
            "histories.sha256": b"hash  data\nhash  call\nhash  peer\n",
            "mongo80/model.py": b"model",
        }
        comparison = {"rule": "public", "against": "sample.fraction", "history": "data"}
        sites = [dict(comparison, step=n, matched=n in (1, 3)) for n in range(1, 5)]
        failed = [{"history": "data", "step": n, "profile": "replica", "command": "aggregate",
                   "obligations": ["sample.fraction"], "type": "violation", "reason": "private value"}
                  for n in (3, 4)]
        self.live = {"target": "mongodb", "suite": "all", "publishedChecks": sites, "failures": failed,
                     "probes": {"publishedChecks": {"checked": 4, "matched": 2},
                                "publishedExamples": {"checked": 0, "matched": 0}},
                     "steps": {"passed": 2, "failed": 2, "total": 4, "uncheckedAfterFailure": 0,
                               "blocked": 0, "unconfirmed": 0}}
        invalid = {"history": "call", "rules": ["client.socket_accept_ms"], "blockedByMissingURI": 0,
                   "callMismatch": {"rules": ["client.socket_accept_ms"], "step": 2, "api": "accept"}}
        peer = {"history": "peer", "rules": ["client.exhaust_flag"],
                "peerMismatch": {"phase": "request", "prior": 0}}
        self.local = {"target": "driver-model", "suite": "socket-calls", "passed": 0, "failed": 2,
                      "programs": 2, "failures": [invalid, peer],
                      "calls": {"total": 3, "matched": 1, "failed": 1, "unattributed": 1, "uncheckedAfterFailure": 0}}
        self.report = {
            "server": "8.0", "libmongoc": "2.6", "format": "mongodb-reference-audit-v1",
            "specSHA256": digest(b"".join(k.encode() + b"\0" + v + b"\0" for k, v in sorted(self.files.items()))),
            "uniqueHistories": 3, "manifestSHA256": digest(self.files["histories.sha256"]),
            "ruleEvidence": {"registered": 4, "channels": {"probes": {"planned": 4, "passed": 2, "rules": 1},
                                                          "examples": {"planned": 0, "passed": 0}}},
            "suites": [self.live, self.local],
        }
        baseline = {"mongodb": {"all"}, "driver-model": {"socket-calls"}}
        active = patch.object(findings, "MINIMUM", baseline)
        active.start()
        self.addCleanup(active.stop)

    def test_shutdown_after_a_verdict_is_a_separate_deployment_failure(self):
        baseline = findings.collect(self.report, self.files)
        shutdown = {"history": "data", "profile": "replica", "step": 0,
                    "type": "shutdown", "command": None, "obligations": []}
        self.live["verdict"] = "failed"
        self.live["failures"].append(shutdown)
        index = findings.collect(self.report, self.files)
        self.assertIn("after `data`", next(findings.shutdown_lines(index)))
        self.assertEqual(index.pop("shutdownFailures"), [{"suite": "all", "history": "data", "profile": "replica"}])
        self.assertEqual(index, baseline)
        self.assertEqual(findings.not_passed(self.live), self.live["failures"][:-1])
        for change in (dict(history="absent"), dict(step=1), dict(step=False), dict(command="shutdown"),
                       dict(obligations=["sample.fraction"]), dict(profile=""), dict(continued=True)):
            self.live["failures"][-1] = {**shutdown, **change}
            with self.assertRaisesRegex(ValueError, "shutdown record"):
                findings.collect(self.report, self.files)
        self.live["failures"][-1] = shutdown
        self.live["verdict"] = "passed"
        with self.assertRaisesRegex(ValueError, "shutdown record"):
            findings.collect(self.report, self.files)

    def test_classification_of_a_short_wait_requires_the_bound_elapsed_time(self):
        rules = {k: rule(k) for k in ("failpoint.block", "failpoint.error")}
        suite = {"target": "mongodb", "suite": "failpoints"}
        site = {"history": "failpoint_delay", "command": "insert", "profile": "test-commands",
                "continued": True, "step": 5, "type": "violation", "obligations": list(rules)}
        self.assertEqual(findings.position(suite, site, rules)[0], "Needs classification")
        from mongo80 import fail_points
        plan, = (p for p in fail_points.histories() if p.name == "failpoint_delay")
        measured = [(i, s.command, s.elapsed.minimum) for i, s in enumerate(plan.steps, 1) if s.elapsed]
        self.assertEqual(measured, [(3, "ping", 500), (5, "insert", 80)])
        for step, command, minimum in measured:
            timed = dict(site, step=step, command=command, elapsedNS=minimum * 1_000_000 - 1)
            title, result = findings.position(suite, timed, rules)
            self.assertEqual(title, "Minimum wait for a blocked command")
            self.assertEqual(result["rules"], ["failpoint.block"])
            self.assertEqual(result["positionRules"], list(rules))
            self.assertEqual((result["minimumMS"], result["elapsedNS"]), (minimum, timed["elapsedNS"]))
            for bad in (dict(step=2), dict(step=4), dict(profile="router"), dict(history="timing"), dict(continued=False),
                        dict(elapsedNS=minimum * 1_000_000), dict(elapsedNS=-1), dict(elapsedNS=False),
                        dict(obligations=["failpoint.error"]), dict(compactionBusy=True)):
                with self.assertRaises(ValueError):
                    findings.position(suite, {**timed, **bad}, rules)

    def test_one_comparison_per_response_even_if_the_primary_step_failed(self):
        index = findings.collect(self.report, self.files)
        item = index["comparisons"]["public"]
        self.assertEqual([item[k] for k in ("both", "stepOnly", "publicOnly", "neither")], [1, 1, 1, 1])
        self.assertEqual(index["channels"], {"step": 2, "call": 1, "peer": 1})
        self.assertNotIn("private value", json.dumps(index))
        self.assertEqual(len(index["topics"]["Fractional sample size"]), 2)
        markdown = findings.markdown(index, "a" * 40, self.files)
        self.assertIn("rules.json#L2", markdown)
        self.assertIn("reviews.json#L3", markdown)
        self.assertIn("Public requirement alone matched | 1", markdown)

    def test_partition_only_uses_the_same_suite_history_and_step(self):
        # Same names, positions and commands on a different deployment
        # do not inherit the comparisons in the original suite.
        repeated = deepcopy(self.live)
        repeated["suite"] = "observer"
        repeated["failures"].reverse()
        repeated["publishedChecks"] = []
        repeated["probes"]["publishedChecks"] = {"checked": 0, "matched": 0}
        self.report["suites"].append(repeated)
        index = findings.collect(self.report, self.files)
        counts = index["failureEvidence"]
        self.assertEqual(counts["failingSelections"], 2)
        self.assertEqual(counts["totals"], {"secondMatched": 1, "neitherMatched": 1, "noComparison": 2,
                                            "afterEarlierFailure": 2})
        topic = "Fractional sample size"
        self.assertEqual(counts["byTopic"][topic], counts["totals"])
        for item in index["topics"][topic]:
            if item["suite"] == "all":
                self.assertEqual(item["comparison"], {"rule": "public", "matched": item["step"] == 3})
            else:
                self.assertNotIn("comparison", item)
            self.assertEqual(item.get("earlierFailure"), 3 if item["step"] == 4 else None)
        self.assertEqual(sum(counts["byTopic"]["Socket accept deadline"].values()), 0)
        rendered = findings.markdown(index, "b" * 40, self.files)
        self.assertIn("Fractional sample size | 4 | 1 | 1 | 2 | 2 | 0 |", rendered)

    def test_failure_partition_rejects_shifted_or_duplicate_comparisons(self):
        index = findings.collect(self.report, self.files)
        for change in ("anchor", "step", "duplicate", "outcome"):
            probes = deepcopy(index["comparisons"])
            row = probes["public"]
            if change == "anchor":
                row["against"] = "client.exhaust_flag"
            if change == "step":
                row["sites"][-1]["step"] += 1
            if change == "duplicate":
                row["sites"].append(row["sites"][0])
            if change == "outcome":
                row["sites"][0]["stepPassed"] = False
            with self.assertRaises(ValueError):
                findings.failure_evidence(deepcopy(index["topics"]), probes, 2)

    def test_enumerated_tail_remains_separate_from_both_passes_and_failures(self):
        self.live["steps"].update(uncheckedAfterFailure=2, total=6)
        self.live["failures"][0]["continued"] = True
        with self.assertRaisesRegex(ValueError, "step verdict"):
            findings.collect(self.report, self.files)
        positions = [{"history": "data", "step": n, "command": "find", "profile": "replica"} for n in (5, 6)]
        self.live["uncheckedPositions"] = positions
        index = findings.collect(self.report, self.files)
        self.assertEqual(findings.not_passed(self.live), [*self.live["failures"], *positions])
        self.assertEqual(index["counts"]["unchecked"], 2)
        self.assertEqual(index["counts"]["failedSteps"], 2)
        output = findings.markdown(index, "a" * 40, self.files)
        self.assertIn("MongoDB passed 2 of 6", output)
        self.assertIn("2 subsequent steps unchecked", output)
        for change in ({"step": 5}, {"step": 7}, {"step": True}, {"command": ""}, {"history": "other"},
                       {"profile": "standalone"}, {"unknown": 1}):
            self.live["uncheckedPositions"] = [positions[0], {**positions[1], **change}]
            with self.assertRaises(ValueError):
                findings.collect(self.report, self.files)
        self.live["uncheckedPositions"] = positions
        self.live["failures"][1]["continued"] = True
        with self.assertRaises(ValueError):
            findings.collect(self.report, self.files)

    def test_unchecked_comparison_is_neither_a_match_nor_a_failure(self):
        probe = self.live["publishedChecks"].pop()
        self.live["probes"]["publishedChecks"]["checked"] -= 1
        with self.assertRaisesRegex(ValueError, "public coverage mismatch"):
            findings.collect(self.report, self.files)
        pending = {k: v for k, v in probe.items() if k != "matched"}
        self.live["uncheckedComparisons"] = [pending]
        index = findings.collect(self.report, self.files)
        row = index["comparisons"]["public"]
        self.assertEqual(len(row["sites"]), 3)
        self.assertEqual(row["unchecked"], [{"suite": "all", "history": "data", "step": 4}])
        self.assertEqual(index["failureEvidence"]["totals"]["noComparison"], 1)
        self.assertEqual(index["failureEvidence"]["totals"]["neitherMatched"], 0)
        self.assertIn("no verdict", findings.markdown(index, "f" * 40, self.files))
        for bad in (probe, dict(pending, step=5), dict(pending, step=1)):
            self.live["uncheckedComparisons"] = [bad]
            with self.assertRaises(ValueError):
                findings.collect(self.report, self.files)
        self.live["uncheckedComparisons"] = [pending]
        self.live["failures"][1]["continued"] = True
        with self.assertRaisesRegex(ValueError, "interruption"):
            findings.collect(self.report, self.files)

    def test_never_infer_a_pass_from_absence_in_an_incomplete_report(self):
        for key in ("blocked", "unconfirmed", "uncheckedAfterFailure"):
            edited = deepcopy(self.report)
            edited["suites"][0]["steps"][key] = 1
            with self.assertRaisesRegex(ValueError, "step verdict"):
                findings.collect(edited, self.files)
        self.report["suites"].pop()
        with self.assertRaisesRegex(ValueError, "incomplete selection"):
            findings.collect(self.report, self.files)

    def test_immutable_source_and_identity(self):
        for name in self.files:
            changed = {**self.files, name: self.files[name] + b" "}
            with self.assertRaisesRegex(ValueError, "contract digest"):
                findings.collect(self.report, changed)
        self.report["manifestSHA256"] = "a" * 64
        with self.assertRaisesRegex(ValueError, "manifest digest"):
            findings.collect(self.report, self.files)

    def test_misattribution_and_duplicate_replies_cannot_hide_in_the_totals(self):
        for field, value in (("step", 1), ("against", "client.exhaust_flag"), ("matched", 0)):
            edited = deepcopy(self.report)
            edited["suites"][0]["publishedChecks"][1][field] = value
            with self.assertRaises(ValueError):
                findings.collect(edited, self.files)
        self.live["failures"][0]["obligations"] = ["client.exhaust_flag"]
        with self.assertRaisesRegex(ValueError, "not bound"):
            findings.collect(self.report, self.files)

    def test_first_compaction_attempt_separates_busy_from_other_failures(self):
        rules = {k: rule(k) for k in ("client.maintenance", "maint.stop", "maint.restart", "maint.immediate_stop")}
        selection = {"target": "mongodb", "suite": "all"}
        failure = {"history": "driver-maintenance_auto", "continued": True, "step": 8, "compactionBusy": True,
                   "command": "autoCompact", "obligations": ["client.maintenance"], "type": "violation",
                   "profile": "standalone"}
        for n, key in enumerate(("maint.stop", "maint.restart", "maint.immediate_stop"), 7):
            for busy in (True, False):
                title, site = findings.position(selection, dict(failure, step=n, compactionBusy=busy), rules)
                self.assertEqual(title, "First attempt to change background compaction")
                self.assertIs(site["compactionBusy"], busy)
                self.assertEqual(site["positionRules"], ["client.maintenance"])
                self.assertEqual(site["rules"], ["client.maintenance", key])
        for edits in ({"history": "driver-maintenance_retry"}, {"step": 4}, {"step": 8.0}, {"command": "compact"},
                      {"continued": False}, {"compactionBusy": 1}, {"obligations": []}, {"profile": "router"}):
            with self.assertRaisesRegex(ValueError, "compaction attempt"):
                findings.position(selection, {**failure, **edits}, rules)

    def test_discovery_and_retry_topics_leave_unrelated_monitoring_unclassified(self):
        common = ["client.api_omitted", "client.monitor"]
        topics = ("faas_function", "fault_clock_refresh", "uri_literal_rejection", "uri_srv_service_warning",
                  "rtt_disconnect", "rtt_negative", "selection_read_previous", "retry_clock_refresh")
        labels = set()
        for suffix in topics:
            field = "client." + suffix
            rules = {k: {} for k in [*common, field]}
            title, keys = findings.classify("example", [*common, field], rules)
            self.assertEqual(keys, [field])
            self.assertNotEqual(title, "Needs classification")
            labels.add(title)
            self.assertEqual(findings.classify("example", common, rules)[0], "Needs classification")
        self.assertEqual(len(labels), len(topics))

    def test_distinguish_batch_size_from_retained_bulk_results(self):
        rules = {"client.bulk_size": {}, "client.bulk_split_errors": {}, "client.bulk_counts": {}}
        for rule, title in (("client.bulk_size", "Size of previously added bulk namespaces"),
                            ("client.bulk_split_errors", "Partial result before the next batch fails")):
            self.assertEqual(findings.classify("driver-example", ["client.bulk_counts", rule], rules),
                             (title, [rule]))

    def test_lookup_commit_counters_are_separate_from_recovery(self):
        rules = {"enlist.counters": {}, "enlist.decision": {}, "route.recovered_count": {}, "wire.frame": {}}
        for key, expected in (("enlist.counters", "Lookup participant counters"),
                              ("enlist.decision", "Lookup commit decision and participant total"),
                              ("route.recovered_count", "Router recovery counters")):
            self.assertEqual(findings.classify("transactions-lookup_writer", ["wire.frame", key], rules),
                             (expected, [key]))

    def test_force_topics_require_the_registered_history_and_related_rules(self):
        for name, (title, fields) in findings.FORCE_TOPICS.items():
            for field in fields.split():
                rules = {field: {}, "wire.frame": {}}
                for prefix in ("", "driver-"):
                    result = findings.classify(prefix + name, [field, "wire.frame"], rules)
                    self.assertEqual(result, (title, [field]))
                for history, key in (("elsewhere", field), (name, "wire.frame")):
                    self.assertEqual(findings.classify(history, [key], rules)[0], "Needs classification")
        key = "option.rotation_comment"
        self.assertEqual(findings.classify("rotation_type_log", [key], {key: {}})[0],
                         "Binary rotation comment")

    def test_directive_matrix_keeps_the_week_rule_without_double_counting_a_failure(self):
        for kind, rule in (("incomplete", "date.input_week_label"), ("complete", "date.parse_sunday")):
            name = "aggregate-date_directives_w_" + kind
            both = [rule, "date.directives"]
            rules = {key: {} for key in [*both, "text.search_empty"]}
            for suffix in ("_field", "_literal"):
                self.assertEqual(findings.classify(name + suffix, both, rules),
                                 ("Date format directives", sorted(both)))
                with self.assertRaisesRegex(ValueError, "overlapping"):
                    findings.classify(name + suffix, [*both, "text.search_empty"], rules)
            self.assertEqual(findings.classify("separate", [rule], rules)[0], "Sunday week and weekday inputs")
            with self.assertRaisesRegex(ValueError, "overlapping"):
                findings.classify(name + "_other", both, rules)

    def test_unclassified_failure_and_a_later_private_mismatch(self):
        extra = self.local["failures"][0]
        extra["postFailure"] = {"mismatch": {**extra["callMismatch"], "step": 3}}
        self.local["calls"].update(total=4, failed=2)
        index = findings.collect(self.report, self.files)
        self.assertEqual(index["channels"]["call"], 1)
        self.assertEqual(index["topics"]["Socket accept deadline"][0]["laterFailure"]["step"], 3)
        self.assertEqual(findings.classify("example", ["other"], {"other": {}}),
                         ("Needs classification", ["other"]))
        with self.assertRaises(ValueError):
            findings.classify("example", ["other"], {})

    def test_rejected_exchange_can_identify_a_call_without_counting_a_second_failure(self):
        self.local["calls"].update(unattributed=0, peerInterrupted=1)
        peer = self.local["failures"][1]
        with self.assertRaisesRegex(ValueError, "peer call"):
            findings.collect(self.report, self.files)
        peer["peerCalls"] = {"call": {"api": "find", "step": 1, "rules": peer["rules"]},
                             "matchedBefore": 0, "matchedCleanup": 0, "result": "different",
                             "refusedConnections": 0}
        index = findings.collect(self.report, self.files)
        self.assertEqual(index["channels"]["peer"], 1)
        self.assertIn("Peer rejections interrupted 1", findings.markdown(index, "a" * 40, self.files))
        peer["peerCalls"]["extra"] = "unexpected"
        with self.assertRaisesRegex(ValueError, "unbound"):
            findings.collect(self.report, self.files)

    def test_private_peer_is_not_a_call_failure(self):
        self.local["calls"].update(unattributed=0, failed=2)
        with self.assertRaisesRegex(ValueError, "private call"):
            findings.collect(self.report, self.files)

    def test_ambiguous_topics_and_unknown_later_failures_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "overlapping"):
            findings.classify("data", ["path.already_null", "sample.fraction"],
                              {"path.already_null": {}, "sample.fraction": {}})
        extra = self.local["failures"][0]
        extra["postFailure"] = {"mismatch": {**extra["callMismatch"], "step": 3,
                                              "rules": ["client.exhaust_flag"]}}
        self.local["calls"].update(total=4, failed=2)
        with self.assertRaisesRegex(ValueError, "unbound later"):
            findings.collect(self.report, self.files)

    def test_literal_examples_need_individual_verdicts(self):
        self.live["probes"]["publishedExamples"].update(checked=1, matched=1)
        self.report["ruleEvidence"]["channels"]["examples"].update(planned=1, passed=1)
        with self.assertRaisesRegex(ValueError, "literal example verdict"):
            findings.collect(self.report, self.files)
