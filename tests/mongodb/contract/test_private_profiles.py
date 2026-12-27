"""Bind the private comparison index to compiled inputs and both independent verdicts."""

from dataclasses import replace
import unittest

import contract
import contract_export
import private_profiles as profiles


def programs():
    entries = {}
    for suite in ("grid-removal", "grid-reject", "exhaust", "metadata", "insert_many"):
        module = contract.DRIVER_SUITES[suite][0]
        names = {case.name for case in module.CASES}
        for case in module.CASES:
            if case.name.endswith("_261") or case.name + "_261" in names:
                entries[case.name] = (suite, case, *case.compile())
    for suite, group in contract.local_cases().items():
        if suite in ("uri-parser", "uri-release", "uri-controls", "socket-calls", "uri-settings", "dns-order",
                     "dns-srv", "bson-time", "bson-prose", "bson-corpus"):
            for plan in group:
                entries[plan.name] = (suite, None, plan, ())
    return entries


class PrivateProfilesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.entries = programs()

    def test_peer_inputs_and_script(self):
        for name in ("peer_grid_remove_3", "exhaust_find_flag", "peer_grid_reject_0"):
            public = self.entries[name]
            alternate = self.entries[name + "_261"]
            suite, case, plan, script = alternate
            self.assertIn("same calls", profiles.peer_relation(public, alternate))
            call = plan.steps[0]
            step = replace(call, request={**call.request, "extra": True})
            changed = replace(plan, steps=(step, *plan.steps[1:]))
            with self.assertRaisesRegex(ValueError, "C call inputs"):
                profiles.peer_relation(public, (suite, case, changed, script))
            with self.assertRaisesRegex(ValueError, "settings"):
                profiles.peer_relation(public, (suite, case, replace(plan, retry_reads=not plan.retry_reads), script))
        with self.assertRaisesRegex(ValueError, "before the additional"):
            profiles.peer_relation(public, (suite, case, plan, public[3]))
        with self.assertRaisesRegex(ValueError, "before the additional"):
            profiles.peer_relation(public, (suite, case, plan, ({"ok": 0}, *script[1:])))

    def test_local_program_pairs_bind_inputs_and_one_differing_result(self):
        counts = {"dns-order": 4, "dns-srv": 8, "uri-settings": 5, "bson-time": 1, "bson-prose": 13, "bson-corpus": 5}
        for key, count in counts.items():
            pairs = [p for p in profiles.comparisons(self.entries, {})["pairs"] if p["suite"] == key]
            self.assertEqual(len(pairs), count)
            for pair in pairs:
                before = self.entries[pair["history"]]
                suite, case, plan, script = self.entries[pair["release"]]
                step = plan.steps[0]
                mutated = replace(step, request={**step.request, "x": True})
                changed = replace(plan, steps=(mutated, *plan.steps[1:]))
                with self.assertRaisesRegex(ValueError, "different local call input"):
                    profiles.local_relation(before, (suite, case, changed, script))
                if key != "uri-settings":
                    with self.assertRaisesRegex(ValueError, "one different"):
                        profiles.local_relation(before, before)

    def test_socket_and_exclusions(self):
        d = profiles.comparisons(self.entries, {})
        self.assertEqual(len(d["skipped"]), 22)
        self.assertEqual(profiles.summary(d)["changedUnit"], 1)
        pair = next(p for p in d["pairs"] if p["suite"] == "socket-calls")
        original = self.entries[pair["history"]]
        with self.assertRaisesRegex(ValueError, "deadline calls"):
            profiles.deadline_relation(original, original)
        missing = self.entries.copy()
        del missing[next(p["history"] for p in d["pairs"] if p["suite"] == "uri-parser")]
        with self.assertRaisesRegex(ValueError, "missing public parser"):
            profiles.comparisons(missing, {})

    def test_independent_verdicts(self):
        public = "peer_grid_remove_3"
        release = public + "_261"
        pair = {name: self.entries[name] for name in (public, release)}
        for key, failures in (("both", {}), ("publicOnly", {release: {}}), ("releaseOnly", {public: {}}),
                              ("neither", {public: {}, release: {}})):
            d = profiles.comparisons(pair, failures)
            self.assertEqual(profiles.summary(d)[key], 1)
            self.assertEqual(profiles.summary(d)["sameCallConditions"], 0)
            self.assertEqual(d["otherFailures"], [release] if release in failures else [])

    def test_controls_do_not_unblock_original(self):
        public = "uri_uri-options_read-preference-options_3"
        release = public.replace("uri_", "uri_release_", 1)
        control = public.replace("uri_", "uri_control_", 1)
        failures = {public: {"postFailure": {"condition": release}, "blockedByMissingURI": 2}}
        d = profiles.comparisons(self.entries, failures)
        counts = profiles.summary(d)
        self.assertEqual((counts["blocked"], counts["blockedWithControl"], counts["sameCallConditions"]), (2, 2, 1))
        d = profiles.comparisons(self.entries, {**failures, control: {}})
        self.assertEqual(profiles.summary(d)["blockedWithControl"], 0)
        with self.assertRaisesRegex(ValueError, "continuation condition"):
            profiles.comparisons(self.entries, {public: {"postFailure": {"condition": control}}})
        suite, case, plan, script = self.entries[control]
        short = replace(plan, steps=plan.steps[:-1])
        with self.assertRaisesRegex(ValueError, "getter"):
            profiles.uri_control(self.entries[public], (suite, case, short, script), 2)

    def test_history_identity(self):
        name = "peer_grid_remove_3"
        suite, case, plan, script = self.entries[name]
        row = {"target": "driver-model", "suite": suite, "programs": 1, "calls": {"total": len(plan.steps)},
               "failures": [], "failed": 0, "passed": 1}
        groups = {suite: [(case, plan, script)]}
        files = {"histories.sha256": contract_export.manifest(contract_export.hashes(groups[suite])).encode()}
        report = {"suites": [row], "libmongoc": "2.6.1"}
        self.assertEqual(profiles.verified_programs(report, files, groups), ({name: self.entries[name]}, {}))
        added = (None, contract.local_cases()["bson-vectors"][0], ())
        future = {**groups, "bson-vectors": [added]}
        self.assertEqual(profiles.verified_programs(report, files, future), ({name: self.entries[name]}, {}))
        extended = contract_export.hashes([*groups[suite], added])
        with self.assertRaisesRegex(ValueError, "different private profiles"):
            profiles.verified_programs(report, {"histories.sha256": contract_export.manifest(extended).encode()}, future)
        with self.assertRaisesRegex(ValueError, "different private profiles"):
            profiles.verified_programs(dict(report, suites=[row, row]), files, future)
        forged = {"histories.sha256": contract_export.manifest({name: "0" * 64}).encode()}
        with self.assertRaisesRegex(ValueError, "digest"):
            profiles.verified_programs(report, forged, groups)
        first = plan.steps[0]
        site = {"api": "different_api", "step": 1, "rules": list(first.rules)}
        row.update(passed=0, failed=1, failures=[{"history": name, "rules": list(first.rules), "callMismatch": site}])
        with self.assertRaisesRegex(ValueError, "private API"):
            profiles.verified_programs(report, files, groups)
