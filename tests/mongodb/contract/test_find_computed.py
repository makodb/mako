"""Check expression values through both pages and unchanged storage after projection."""

from copy import deepcopy
import unittest

from mongo80 import find_computed as cases, stable_client
from mongo80.terms import Millis, Violation, check


def rows(step):
    cursor = step.expect.fields["cursor"].fields
    return cursor["nextBatch" if step.command == "getMore" else "firstBatch"]


class ComputedFind(unittest.TestCase):
    def test_inventory_and_report_examples(self):
        one, two, _ = list(cases.histories())
        first, final = one.steps[1:3]
        self.assertEqual([len(rows(s)) for s in (first, final)], [2, 1])
        self.assertEqual([r["area"] for r in rows(first)], ["294 cm", "685.5 cm"])
        self.assertEqual(rows(final), [{"item": "sheet", "status": "No status found", "area": "88 in",
                                        "reportNumber": 1}])
        a, b = rows(two.steps[1])
        c, = rows(two.steps[2])
        self.assertEqual([r["name"] for r in (a, b, c)], ["Lin Lo", "Uma Gill", "Ivo Moss"])
        self.assertEqual([r["awards"] for r in (a, b, c)], [2, 0, 0])
        self.assertTrue(all(r["reportDate"] == "2000-02-29" for r in (a, b, c)))
        self.assertEqual(a["birth"], Millis(0))
        self.assertNotIn("birth", b)
        self.assertNotIn("contribs", b)
        self.assertEqual(c["contribs"], [])
        for plan in (one, two):
            check(rows(plan.steps[-1]), plan.steps[0].request["documents"], {})

    def test_both_variables_in_filter_projection_and_shadowing(self):
        h = cases.history(cases.bound, driver=False)
        start, f1, m1, m2, f2, m3, end = h.steps
        for find, more, expected, number in ((f1, [m1, m2], 10, 0), (f2, [m3], -2, 2)):
            combined = rows(find) + sum((rows(s) for s in more), [])
            self.assertIn(cases.BOUND, find.rules)
            self.assertEqual(len(combined), 5 - number)
            for n, row in enumerate(combined, number):
                item = {"_id": n, "v": n + expected, "copy": [n, expected, None],
                        "local": expected + 1, "summary": {"state": "active", "total": 2*n + 1}}
                if n > number:
                    item["include"] = True
                check(row, item, {})
                with self.assertRaises(Violation):
                    check(row, {**item, "local": expected}, {})
        check(rows(end), start.request["documents"], {})

    def test_driver_observes_each_cursor_and_unchanged_read(self):
        for example, client in zip(cases.CASES, stable_client.ordinary(cases.clients()), strict=True):
            original, queries = example()
            check(client.steps[-1].expect.fields["rows"], original, {})
            for call, (selector, opts) in zip(client.steps[1:-1], queries, strict=True):
                body = call.expect.fields
                self.assertEqual(call.request["filter"], selector)
                self.assertEqual(call.request["opts"]["projection"], opts["projection"])
                expected = 3 if len(body["rows"]) == 5 else 2
                self.assertEqual([e["name"] for e in body["events"]], ["find"] + ["getMore"] * (expected - 1))
                self.assertIn(cases.CLIENT, call.rules)
                changed = deepcopy(body["rows"])
                changed[0]["extra"] = 0
                with self.assertRaises(Violation):
                    check(body["rows"], changed, {})
