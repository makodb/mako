import unittest

import contract
from mongo80 import index_quorum as q
from mongo80.fields import compatible
from mongo80.terms import Unsupported, Violation, check


class QuorumTests(unittest.TestCase):
    def test_entire_in_progress_build_can_change_its_threshold(self):
        build = q.Build(q.NAMES, 3)
        self.assertFalse(build.ready(2))
        successor, changed = build.change(q.NAMES[::-1], "majority")
        self.assertTrue(changed)
        self.assertTrue(successor.ready(2))
        self.assertFalse(successor.ready(1))
        single, changed = successor.change(q.NAMES, 1)
        self.assertTrue(changed)
        self.assertTrue(single.ready(1))
        self.assertFalse(build.ready(2))
        self.assertEqual([q.votes("majority", n) for n in range(1, 6)], [1, 2, 2, 3, 3])

    def test_invalid_membership_or_disabled_build_retains_original(self):
        build = q.Build(q.NAMES, 3)
        for names in ([], q.NAMES[:1], ["by_x"] * 2, ["by_x", "other"], [1, {}], "by_x"):
            self.assertEqual(build.change(names, 1), (build, False))
        self.assertEqual(build.change(q.NAMES, 0), (build, False))
        for value in (False, -1, 1.0, 4, "tenant"):
            with self.assertRaises(Unsupported):
                build.change(q.NAMES, value)
        for state in (q.Build(q.NAMES, 3, 0), q.Build(q.NAMES, 3, active=False)):
            self.assertEqual(state.change(q.NAMES, "majority"), (state, False))

    def test_separately_quoted_type_names_are_extracted_as_a_union(self):
        fields = contract.coverage(command=q.COMMAND)[q.COMMAND]["fields"]
        row, = [f for f in fields if f["path"] == "commitQuorum"]
        self.assertEqual(row["typeLabel"], "int or string")
        self.assertTrue(compatible(row["typeLabel"], 1))
        self.assertTrue(compatible(row["typeLabel"], "majority"))
        self.assertFalse(compatible(row["typeLabel"], True))

    def test_no_active_build_success_is_credited(self):
        attempts = [s for h in contract.compile_plans("index-quorum") for s in h.steps if s.command == q.COMMAND]
        self.assertEqual(len(attempts), 8)
        for step in attempts:
            if "api" in step.request:
                self.assertIs(step.expect.fields["success"], False)
                with self.assertRaises(Violation):
                    check(step.expect.fields["error"], {"code": 1, "domain": "other", "message": "io"}, {})
                response = step.expect.fields["reply"]
            else:
                response = step.expect
            with self.assertRaises(Violation):
                check(response, {"ok": 1}, {})
        calls = q.client().steps
        self.assertEqual([c.command for c in calls[-4:]], ["listIndexes", q.COMMAND, "listIndexes", "find"])
