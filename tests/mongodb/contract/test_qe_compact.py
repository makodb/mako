import copy
from dataclasses import replace
import unittest

import contract
from mongo80 import qe_compact as c, queryable as q
from mongo80.terms import Violation, check
import published_qe_compact as audit
import sources


class CompactTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_all_published_compactions(self):
        entries = [row for row in sources.rows("conditional") if row["model"] == "qe_compact"]
        self.assertEqual(entries, list(audit.cases(self.inputs)))
        self.assertEqual([row["explicitHistory"] for row in entries], [p.name for p in c.histories(self.inputs)])
        self.assertEqual([len(row.get("expectEvents", [{"events": []}])[0]["events"]) for row in entries], [6, 0, 8])
        changed = copy.deepcopy(self.inputs)
        tokens = changed[0]["compaction"]
        tokens["range"][c.RANGE.path]["anchorPaddingToken"] = tokens["equality"][q.INDEXED]
        with self.assertRaises(ValueError):
            list(audit.cases(changed))

    def test_do_not_inject_expected_payloads(self):
        for mode in (c.EQUALITY, c.INDEX, c.PLAIN):
            example = c.Example(mode)
            step = example.compact(self.inputs)
            self.assertEqual(step.request["command"], {c.COMMAND: q.COLL})
            command = step.expect.fields["events"][-1]["command"]
            self.assertEqual("compactionTokens" in command.fields, mode != c.PLAIN)
            self.assertEqual("encryptionInformation" in command.fields, mode == c.INDEX)
            if mode != c.INDEX:
                with self.assertRaises(Violation):
                    check(command, dict(command.fields, encryptionInformation={}), {})
            if mode != c.PLAIN:
                with self.assertRaises(Violation):
                    check(command, dict(command.fields, compactionTokens={}), {})
            else:
                with self.assertRaises(Violation):
                    check(step.expect.fields["reply"], {"ok": 0, "code": 40414, "errmsg": "unrelated"}, {})

    def test_succeeded_event_is_mandatory(self):
        for mode in (c.EQUALITY, c.INDEX):
            plan = c.Example(mode).program(self.inputs)
            step, = [s for s in plan.steps if c.COMPACT in s.rules]
            expected = step.expect.fields["succeeded"]
            self.assertEqual([event["name"] for event in expected], [e["name"] for e in step.expect.fields["events"]])
            short = replace(step, expect=replace(step.expect, fields={**step.expect.fields, "succeeded": expected[:-1]}))
            with self.assertRaisesRegex(ValueError, "compaction success"):
                contract.driver_events(plan, short, set(), set())
            with self.assertRaises(Violation):
                check(expected, [{"name": item["name"], "reply": {"ok": 0}} for item in expected], {})
