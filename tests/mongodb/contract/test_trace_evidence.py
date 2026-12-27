import json
import unittest

import trace_evidence as facts
from mongo80 import trace_fields, trace_errors, trace_cursors, trace_tree, trace_prose
from mongo80.terms import Contains, check, Violation


def nominal(pattern):
    if type(pattern) is Contains:
        return {k: nominal(p) for k, p in pattern.fields.items()}
    return pattern


class TraceEvidence(unittest.TestCase):
    def test_round_trip_every_trace_predicate_and_one_failed_field(self):
        plans = [p for m in (trace_fields, trace_errors, trace_cursors, trace_tree, trace_prose)
                 for p in m.histories()]
        records, passed = [], []
        for plan in plans:
            step, = plan.steps
            source = nominal(step.expect)
            source.update(discard="undeclared", trace="unrelated")
            sample = facts.project(step.expect, source)
            check(step.expect, sample, {})
            self.assertNotIn("discard", sample)
            self.assertNotIn("trace", sample)
            records.append({"history": plan.name, "sample": sample})
            passed.append((plan.name, plan.profile, 1))
            for key in step.expect.fields:
                missing = {k: v for k, v in source.items() if k != key}
                with self.assertRaises(Violation):
                    check(step.expect, facts.project(step.expect, missing), {})
        replay = json.loads(json.dumps(records, sort_keys=True))
        self.assertEqual(facts.summarize(replay, plans, passed), records)
        with self.assertRaises(ValueError):
            facts.summarize(replay[:-1], plans, passed[:-1])
        with self.assertRaises(ValueError):
            facts.summarize(replay[:-1] + replay[:1], plans, passed)
        replay[0]["sample"]["result"] = "server"
        with self.assertRaises(ValueError):
            facts.summarize(replay, plans, passed)
        self.assertEqual(facts.summarize(replay, plans, passed[1:]), replay)

    def test_replay_preserves_actual_type_and_null_and_rejects_new_text(self):
        step, = trace_errors.history("server_code").steps
        values = {**nominal(step.expect), "firstError": None}
        sample = facts.project(step.expect, values)
        self.assertIn("firstError", sample)
        self.assertIsNone(sample["firstError"])
        self.assertEqual(sample["firstStatus"], "2")
        for value in (2, None, False, "unexpected", ["unexpected"]):
            data = dict(values, firstStatus=value)
            projected = facts.project(step.expect, data)
            self.assertNotIn("unexpected", json.dumps(projected))
            facts.validate(step, projected, False)
            with self.assertRaises(Violation):
                check(step.expect, projected, {})
        for extra in ({"raw": {}}, {"firstError": "unrecognized"}, {"commands": ["find", "unrecognized"]}):
            with self.assertRaises(ValueError):
                facts.validate(step, {**sample, **extra}, False)

    def test_only_the_asked_for_fields_survive(self):
        step, = trace_fields.history("kind").steps
        actual = nominal(step.expect)
        actual["operation"] = {"kind": "INTERNAL", "trace": "unspecified", "db.query.text": "unspecified"}
        actual["command"]["exception.type"] = "unspecified"
        projected = facts.project(step.expect, actual)
        self.assertEqual(projected["operation"], {"kind": "INTERNAL"})
        self.assertNotIn("unspecified", json.dumps(projected))
        with self.assertRaises(Violation):
            check(step.expect, projected, {})

    def test_projection_is_closed_to_unreviewed_predicates(self):
        for pattern in (Contains({}, ("x",)), "unregistered", facts.OTHER, [facts.OTHER]):
            with self.assertRaises(ValueError):
                facts.project(pattern, "unused")
        self.assertEqual(facts.safe([0] * 33), facts.OTHER)
        self.assertEqual(facts.safe({"_id": 1, "other": True}), facts.OTHER)
