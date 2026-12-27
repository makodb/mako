from copy import deepcopy
import unittest

import contract
import sources
from mongo80 import watch_programs, watch_scope as model
from mongo80.terms import Kind, Ref, Unsupported, Violation, check


class WatchScope(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {r["testIndex"]: r for r in sources.rows("watch_scope") if r["suite"] == watch_programs.BASE}
        cls.plans = {i: model.compile_program(row) for i, row in cls.rows.items()}

    def test_selected_events_follow_the_writers_identifiers_in_order(self):
        for i, emitted in ((13, (0,)), (14, (0,)), (15, (2,)), (16, (1,)), (17, (0, 2)), (18, (0, 1, 2))):
            plan, offsets = self.plans[i]
            calls = [plan.steps[j] for j in offsets]
            inserts = [s for s in calls if s.command == "insert"]
            events = [s for s in calls if model.SCOPE in s.rules]
            self.assertEqual(len(events), len(emitted))
            self.assertEqual(calls[0].expect.fields["events"][0]["command"].fields["cursor"], {})
            for j, (step, pos) in enumerate(zip(events, emitted, strict=True)):
                event = step.expect.fields["event"].fields
                ident = Ref("changeId" + str(pos), Kind.OBJECT_ID)
                self.assertEqual(event["documentKey"], {"_id": ident})
                self.assertEqual(event["fullDocument"]["_id"], ident)
                self.assertEqual(event["ns"]["db"], inserts[pos].request["database"])
                self.assertEqual(event["ns"]["coll"], inserts[pos].request["collection"])
                self.assertEqual(inserts[pos].request["clientSlot"], 1)
                commands = step.expect.fields["continuations"]
                if j == 0:
                    with self.assertRaises(Violation):
                        check(commands, [], {})
                else:
                    check(commands, [], {})
                with self.assertRaises(Violation):
                    check(commands, [{"name": "aggregate"}], {})

    def test_reject_wrong_slot_and_misrouted_writer(self):
        plan = deepcopy(self.plans[16][0])
        op = next(s for s in plan.steps if s.command == "insert")
        op.request["clientSlot"] = 2
        with self.assertRaisesRegex(ValueError, "invalid published watch"):
            contract.validate([plan], contract.rulebook(), "client")
        row = deepcopy(self.rows[15])
        row["steps"][3]["actor"] = "globalDb1Collection0"
        with self.assertRaisesRegex(Unsupported, "visible change"):
            model.compile_program(row)
