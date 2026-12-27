import unittest

from mongo80 import exchange as ex
from mongo80.terms import Long, Violation, check


def response(plan, rows):
    return {"ok": 1, "cursor": {"id": Long(0), "ns": plan.name + "." + ex.COLL, "nextBatch": rows}}


class Exchange(unittest.TestCase):
    def test_round_robin_deals_a_complementary_pair(self):
        plan = ex.consumers("turns", "roundrobin")
        first, second = plan.steps[-2:]
        for i in (0, 1):
            env = {}
            sent = response(plan, ex.ROWS[i::2])
            check(first.expect, sent, env)
            for wrong in (sent, response(plan, ex.ROWS[:3]), response(plan, [])):
                with self.assertRaises(Violation):
                    check(second.expect, wrong, env)
            check(second.expect, response(plan, ex.ROWS[1 - i::2]), env)

    def test_two_distinct_cursor_ids_and_one_assignment_per_interval(self):
        plan = ex.consumers("reverse", "keyRange", reverse=True)
        opened, first, second = plan.steps[-3:]

        def live(k):
            return {"ok": True, "cursor": {"id": Long(k), "ns": plan.name + "." + ex.COLL, "firstBatch": []}}

        env = {}
        for cursors in ([live(1)], [live(1), live(1)], [live(0), live(2)]):
            with self.assertRaises(Violation):
                check(opened.expect, {"ok": 1, "cursors": cursors}, env)
        self.assertEqual(env, {})
        check(opened.expect, {"ok": 1, "cursors": [live(1), live(2)]}, env)
        check(first.expect, response(plan, ex.ROWS[3:]), env)
        check(second.expect, response(plan, ex.ROWS[:3]), env)
        with self.assertRaises(Violation):
            check(first.expect, response(plan, ex.ROWS[4:]), env)
