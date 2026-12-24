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

    def test_only_the_registered_schedule_has_a_special_control(self):
        def role(history, bad, good, path, expected):
            classify = input_evidence.special
            self.assertEqual(classify(history, bad, good, path), expected)
            self.assertIsNone(classify(history, good, bad, path))
            self.assertIsNone(classify(history, bad, good, "other"))
            self.assertIsNone(classify(replace(history, name="other"), bad, good, path))
            changes = list(history.steps)
            changes[good - 1] = replace(changes[good - 1], on_member=True)
            self.assertIsNone(classify(replace(history, steps=tuple(changes)), bad, good, path))

        reference = input_evidence.special_plans()
        alias = reference["alias_typed_placement_namespace"]
        role(alias, 4, 9, "shardcollection", "alias")
        self.assertIsNone(input_evidence.special(alias, 4, 9, "shardCollection"))
        feed = reference["typed_query_externalDataSources"]
        role(feed, 1, 2, "$_externalDataSources", "feed")
        changed = (feed.steps[0], replace(feed.steps[1], feeds=()), feed.steps[2])
        self.assertIsNone(input_evidence.special(replace(feed, steps=changed), 1, 2, "$_externalDataSources"))
        move = reference["move_complete_tasks"]
        bad, *_, good = [i for i, s in enumerate(move.steps, 1) if s.command == "moveCollection"]
        role(move, bad, good, "oplogBatchApplierTaskCount", "overlap")
        changed = list(move.steps)
        changed[good - 1] = replace(changed[good - 1], start_before=1)
        self.assertIsNone(input_evidence.special(replace(move, steps=tuple(changed)), bad, good,
                                                 "oplogBatchApplierTaskCount"))

    def test_an_intervening_failure_withholds_concurrent_credit(self):
        command = "moveCollection"
        path = "oplogBatchApplierTaskCount"
        control = {"schedule": "overlap", "submitted": 2, "step": 6, "verified": True, "complete": False}
        hit = {**self.site, "command": command, "profile": "two-shards", "scheduledControls": [control]}
        row = {"command": command, "path": path, "boundary": "rejection", "rejections": [hit]}
        fields = {(command, path): [{"type": "int"}]}
        def result(missed):
            evidence = {"paths": [row], "totals": input_report.summarize([row])}
            return input_report.reconcile(evidence, fields, {"probe"}, {"all"}, missed)
        missed = {("probe", 3): ("two-shards", "insert")}
        counts = result(missed)["totals"]
        self.assertEqual((counts["paired"], counts["scheduled"], counts["passedScheduled"]), (0, 1, 0))
        self.assertEqual(counts["additionalScheduled"], 0)
        control["complete"] = True
        with self.assertRaisesRegex(ValueError, "history verdict"):
            result(missed)
        self.assertEqual(result({})["totals"]["additionalScheduled"], 1)
        for change in ({"submitted": 1}, {"submitted": 6}, {"step": 1}, {"schedule": "feed"},
                       {"schedule": "other"}, {"complete": 1}, {"verified": False}):
            hit["scheduledControls"] = [{**control, **change}]
            with self.assertRaises(ValueError):
                result({})

    def test_removing_a_numbered_child_preserves_the_bound_parent(self):
        cmd = "killAllSessionsByPattern"
        path = cmd + "[].lsid.txnNumber"
        root = {"id": Binary(b"id"), "uid": Binary(b"owned")}
        child = {**root, "txnNumber": 3, "txnUUID": Binary(b"child")}
        request = {cmd: [{"lsid": child}], "$db": "admin"}
        changes = input_report.removed_fields(path)
        self.assertEqual(changes, [path, cmd + "[].lsid.txnUUID"])
        result = input_evidence.without(request, changes)
        self.assertEqual(result, {cmd: [{"lsid": root}], "$db": "admin"})
        self.assertIn("txnUUID", request[cmd][0]["lsid"])
        with self.assertRaises(ValueError):
            input_evidence.without({cmd: request[cmd] * 2}, changes)

    def test_omission_requires_the_typed_rejection_and_resulting_state(self):
        import declaration_coverage
        import sources
        fields = {k: v for k, v in input_report.inventory(sources.rows("declarations")).items()
                  if k in input_report.RESTRICTIONS}
        expected = {k: reason for k, (reason, _) in declaration_coverage.NON_SUCCESS.items()
                    if reason != "clean-exit"}
        self.assertEqual({k: v[0] for k, v in input_report.RESTRICTIONS.items()}, expected)
        plans = {p.name: ("all", p) for p in input_evidence.restricted_plans().values()}
        def extract(missed):
            rows = input_evidence.collect(plans, missed)["paths"]
            rows = [r for r in rows if (r["command"], r["path"]) in fields]
            return {"paths": rows, "totals": input_report.summarize(rows)}
        def verify(evidence, missed):
            return input_report.reconcile(evidence, fields, set(plans), {"all"}, missed)["totals"]
        data = extract({})
        counts = verify(data, {})
        self.assertEqual((counts["passedOmission"], counts["passedPair"]), (12, 0))
        missed = {("decl_reject_temp", 2): ("standalone", "listCollections")}
        self.assertEqual(verify(extract(missed), missed)["passedOmission"], 11)
        with self.assertRaisesRegex(ValueError, "history verdict"):
            verify(data, missed)
        for change in ("removed", "typed", "order", "ordinaryRule", "complete", "missing", "positive"):
            altered = deepcopy(data)
            row, = (r for r in altered["paths"] if r["path"] == "temp")
            hit, = row["rejections"]
            proof = hit["omission"]
            if change == "typed":
                proof["typed"].pop()
            elif change == "missing":
                del hit["omission"]
            elif change == "order":
                proof["ordinary"]["step"] = proof["typed"][-1]["step"]
            elif change == "positive":
                hit["controls"] = [proof["ordinary"]]
            else:
                proof[change] = 1
            with self.assertRaises(ValueError):
                verify(altered, {})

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
