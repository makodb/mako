import unittest

from mongo80 import bulk_cleanup as cleanup
from mongo80.terms import Long, Unsupported, Violation, check


class Cleanup(unittest.TestCase):
    def test_original_indexes_summary_and_getmore_error_survive_cleanup(self):
        self.assertEqual(len({x.name for x in cleanup.CASES}), 4)
        for case in cleanup.CASES:
            plan, replies = case.compile()
            call, = plan.steps
            self.assertEqual(call.rules, case.rules)
            self.assertEqual([x["name"] for x in call.expect.fields["events"]],
                             ["bulkWrite", "getMore", "killCursors"])
            self.assertEqual(replies[0]["cursor"]["id"], cleanup.CURSOR)
            self.assertEqual(call.expect.fields["events"][2]["command"].fields["cursors"], [cleanup.CURSOR])
            self.assertEqual(replies[1], cleanup.PAGE_ERROR)
            self.assertEqual(replies[2], cleanup.CLOSE_ERROR if case.close_error else cleanup.CLOSED)
            self.assertEqual(call.expect.fields["exception"].fields["errorReply"], replies[1])
            expected = call.expect.fields["result"]
            i = 0 if case.ordered else 1
            self.assertEqual(expected["insertedCount"], Long(2))
            self.assertEqual(expected["insertResults"], {str(i): {"insertedId": (15, 25)[i]}})
            with self.assertRaises(Violation):
                check(expected, {**expected, "insertResults": {"0": {"insertedId": 15}, "1": {"insertedId": 25}}}, {})
        with self.assertRaises(Unsupported):
            cleanup.Case(1, True)

    def test_independent_start_completion_pairs_and_distinct_failures(self):
        plan, _ = cleanup.Case(True, True).compile()
        expected = plan.steps[0].expect.fields["attemptEvents"]
        observed = []
        for i, name in enumerate(("bulkWrite", "getMore", "killCursors")):
            pair = {"requestId": Long(5 + i), "commandName": name}
            observed.append({**pair, "phase": "started"})
            if not i:
                observed.append({**pair, "phase": "succeeded"})
            else:
                observed.append({**pair, "phase": "failed",
                                 "failure": cleanup.PAGE_ERROR if i == 1 else cleanup.CLOSE_ERROR})
        check(expected, observed, {})
        for wrong in (observed[:-2], observed[:-1], [*observed[:-1], {**observed[-1], "requestId": Long(6)}],
                      [*observed[:-1], {**observed[-1], "failure": cleanup.PAGE_ERROR}],
                      [*observed[:-1], {**observed[-1], "phase": "succeeded"}]):
            with self.assertRaises(Violation):
                check(expected, wrong, {})
