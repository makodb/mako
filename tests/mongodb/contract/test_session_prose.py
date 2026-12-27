from copy import deepcopy
import unittest

import contract
import session_prose as prose
import sources
from mongo80.terms import Timestamp


class SessionProse(unittest.TestCase):
    def test_section_status_and_c_registration(self):
        rows = sources.rows("session_prose")
        self.assertEqual([row["number"] for row in rows], list(range(1, 24)))
        self.assertEqual({row["number"] for row in rows if not row["links"]}, {7, 15, 16, 17, 23})
        self.assertEqual([row["number"] for row in rows if "cTest" in row], [1, 3, 21, 22])
        self.assertEqual(len(rows[-1]["readOnly"]), 3)
        methods = rows[3]["cMethods"]
        self.assertEqual(len({m["registration"] for m in methods}), 33)
        self.assertEqual({m["name"] for m in methods if not m["wrongClient"]}, set(prose.SETTERS))
        self.assertEqual([len(rows[i-1]["links"]) for i in (4, 5, 6, 10, 11)], [47, 45, 45, 47, 25])
        self.assertEqual(sum(len(row["links"]) for row in rows), 237)

    def test_three_literal_snapshot_cases(self):
        plans = contract.compile_plans("session-prose")
        self.assertEqual(len(plans), 99)
        for number in (1, 21, 22):
            item, = (p for p in plans if p.name == f"driver-session_prose_{number}")
            key = f"client.session_prose_{number}"
            error, = [s for s in item.steps if key in s.rules]
            self.assertFalse(error.expect.fields["success"])
            self.assertTrue(error.expect.fields["error"].fields["sessionFailure"])
            self.assertEqual(error.expect.fields["events"], [])
            if number == 21:
                setter, = [s for s in item.steps if s.request["api"] == "mongoc_session_opts_set_snapshot_time"]
                self.assertEqual(setter.request["input"], Timestamp(1 << 32))
            if number == 22:
                self.assertIn("time", error.expect.absent)

    def test_reject_detached_rule_history_and_source(self):
        plans = contract.compile_plans("session-prose")
        rows = sources.rows("session_prose")
        rules = deepcopy(contract.rulebook())
        changed = deepcopy(rows)
        changed[3]["cMethods"].pop()
        with self.assertRaisesRegex(ValueError, "C session method"):
            prose.validate(changed, plans, rules)
        with self.assertRaisesRegex(ValueError, "rule site"):
            prose.validate(rows, [p for p in plans if p.name != "driver-session_checkout"], rules)
        changed = deepcopy(rows)
        changed[10]["links"].pop()
        with self.assertRaisesRegex(ValueError, "mapping 11"):
            prose.validate(changed, plans, rules)
        rules["client.session_prose_1"]["evidence"] = [prose.PROSE + "#L231-L240"]
        with self.assertRaisesRegex(ValueError, "citation"):
            prose.validate(rows, plans, rules)
