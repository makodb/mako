from copy import deepcopy
import unittest

import evidence_split as split


class Counterparts(unittest.TestCase):
    def setUp(self):
        self.rules = {"primary": {}, "secondary": {"publishedAgainst": "primary"},
                      "wire": {}, "private": {}, "ok": {}}
        self.sites = {"secondary": {"against": "primary", "sites": [
            dict(history="case", suite="one", step=1, matched=True, stepPassed=False),
            dict(history="case", suite="two", step=1, matched=False, stepPassed=False),
            dict(history="case", suite="two", step=2, matched=False, stepPassed=True)]}}
        self.details = {"primary": {("steps", "one", "case", 1), ("steps", "two", "case", 1)},
                        "wire": {("steps", "one", "case", 1)},
                        "secondary": {("probes", "two", "case", 1), ("probes", "two", "case", 2)},
                        "private": {("programs", "one", "case", None)}}
        self.gaps = {key: {"planned": len(v) + int(key == "secondary"), "passed": int(key == "secondary")}
                     for key, v in self.details.items()}

    def test_both_directions_without_shared_or_cross_suite_credit(self):
        snapshot = deepcopy((self.rules, self.sites, self.details, self.gaps))
        rows, groups, checks = split.summarize(self.rules, self.sites, self.details, self.gaps)
        self.assertEqual(rows, {(split.GENERAL, "all"): 1, (split.GENERAL, "none"): 3,
                                (split.SEPARATE, "some"): 1})
        self.assertEqual(groups[split.GENERAL, split.NONE, "none"], 2)
        self.assertEqual(groups[split.GENERAL, split.SOME, "none"], 1)
        self.assertEqual(groups[split.SEPARATE, split.SOME, "some"], 1)
        self.assertEqual(checks[split.GENERAL, "matched"], 1)
        self.assertEqual(checks[split.SEPARATE, "matched"], 1)
        self.assertEqual(snapshot, (self.rules, self.sites, self.details, self.gaps))

    def test_all_missed_positions_must_have_matches(self):
        self.sites["secondary"]["sites"][1]["matched"] = True
        self.details["secondary"].remove(("probes", "two", "case", 1))
        self.gaps["secondary"]["planned"] -= 1
        _, groups, _ = split.summarize(self.rules, self.sites, self.details, self.gaps)
        self.assertEqual(groups[split.GENERAL, split.EVERY, "none"], 1)
        self.assertEqual(groups[split.SEPARATE, split.EVERY, "some"], 1)

    def test_reject_unbound_missing_duplicate_and_contradictory_evidence(self):
        group = self.sites["secondary"]
        sites = group["sites"]
        for change in ({"against": "ok"}, {"unchecked": [sites[0]]}, {"sites": sites[:-1]},
                       {"sites": sites + [sites[0]]}, {"sites": [{**sites[0], "stepPassed": True}, *sites[1:]]}):
            with self.assertRaises(ValueError):
                split.summarize(self.rules, {"secondary": {**group, **change}}, self.details, self.gaps)
        with self.assertRaises(ValueError):
            split.summarize(self.rules, self.sites, {**self.details, "wire": set()}, self.gaps)
