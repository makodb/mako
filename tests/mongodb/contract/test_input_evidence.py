"""A declaration error by itself cannot demonstrate a one-field contrast."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import input_evidence
import input_report
import release_inputs
from mongo80.terms import Binary, History, Step, fail, ok


class InputEvidence(unittest.TestCase):
    def setUp(self):
        self.site = {"command": "find", "history": "probe", "step": 1, "suite": "all",
                     "profile": "standalone", "verified": True, "occurrence": 0}
        self.bad = Step((), {"find": "c", "filter": Binary(b"x")}, fail(14))
        self.good = Step((), {"find": "c", "filter": {"x": 1}}, ok())
        self.fields = {("find", "filter"): [{"type": "document"}]}

    def controls(self, *others, missed=()):
        item = {"path": "filter", "definitions": self.fields["find", "filter"]}
        types = {"document": {"kind": "types", "bson": ["object"]}}
        audit = release_inputs.RequestAudit(types, contract.handles)
        plan = History("probe", (self.bad, *others))
        for i, s in enumerate(plan.steps, 1):
            audit.bind({}, s, {**self.site, "step": i})
        return list(input_evidence.controls(audit, plan, item, self.site, missed))

    def test_same_history_endpoint_framing_and_one_typed_difference(self):
        control = self.good
        for altered in (replace(control, flags=2), replace(control, sequence="docs"),
                        replace(control, on_member=True), replace(control, start_before=1),
                        replace(control, request={"find": "other", "filter": {}}),
                        replace(control, request={"find": "c", "filter": []}),
                        replace(control, expect=ok(writeErrors=[])), replace(control, expect=fail(14))):
            self.assertEqual(self.controls(altered), [])
        self.assertEqual(self.controls(replace(control, reopen_before=True), control), [])
        self.assertEqual(self.controls(control), [{"step": 2, "verified": True}])
        self.assertEqual(self.controls(control, missed={("probe", 2)}), [{"step": 2, "verified": False}])

    def test_failed_duplicate_drops_pair_credit_and_another_control_can_restore_it(self):
        hit = {**self.site, "controls": self.controls(self.good, missed={("probe", 2)})}
        row = {"command": "find", "path": "filter", "boundary": "rejection", "rejections": [hit]}
        data = {"totals": input_report.summarize([row]), "paths": [row]}
        def verify(evidence):
            return input_report.reconcile(evidence, self.fields, {"probe"}, {"all"},
                                          {("probe", 2): ("standalone", "find")})
        counts = verify(data)["totals"]
        self.assertEqual((counts["paired"], counts["passedPair"], counts["passedRejection"]), (1, 0, 1))
        for key, value in (("step", 1), ("verified", True)):
            changed = deepcopy(data)
            changed["paths"][0]["rejections"][0]["controls"][0][key] = value
            with self.assertRaises(ValueError):
                verify(changed)
        hit["controls"].append({"step": 3, "verified": True})
        with self.assertRaisesRegex(ValueError, "totals"):
            verify(data)
        data["totals"] = input_report.summarize([row])
        self.assertEqual(verify(data)["totals"]["passedPair"], 1)
        data["paths"].append(row)
        with self.assertRaisesRegex(ValueError, "missing or repeated"):
            verify(data)

    def test_bson_tags_need_distinct_occurrences_and_all_must_be_present(self):
        fields = {("*", "comment"): [{"type": "IDLAnyType"}]}
        types = {t: {**self.site, "step": n} for n, t in enumerate(sorted(input_report.TYPES), 1)}
        row = {"command": "*", "path": "comment", "boundary": "allTypes", "examples": types}
        data = {"totals": input_report.summarize([row]), "paths": [row]}
        input_report.reconcile(data, fields, {"probe"}, {"all"}, {})
        types["bool"] = types["int"]
        with self.assertRaisesRegex(ValueError, "repeated"):
            input_report.reconcile(data, fields, {"probe"}, {"all"}, {})
        del types["bool"]
        with self.assertRaisesRegex(ValueError, "BSON examples"):
            input_report.reconcile(data, fields, {"probe"}, {"all"}, {})
