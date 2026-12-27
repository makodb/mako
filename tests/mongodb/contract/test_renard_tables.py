"""Each historical prediction stays distinguishable from the recent table."""

from dataclasses import replace
import unittest

import renard_tables
import run
from mongo80 import renard_cases as cases, stable_client
from mongo80.terms import Violation, check, same_pattern


class DatedRenardTables(unittest.TestCase):
    def page(self, revision):
        header = "<tr>" + "".join(f"<th>{k}</th>" for k in ("R5", "R10", "R20", "R40", "R80 add'l")) + "</tr>"
        rows = "".join(f"<tr><td>{a / 100:.2f}</td><td>{b / 100:.2f}</td></tr>"
                       for a, b in zip(cases.SERIES["R40"], renard_tables.TABLES[revision][0], strict=True))
        return f'<script>{{"wgRevisionId":{revision}}}</script><table>{header}{rows}</table>'

    def test_reject_wrong_revision_missing_or_reordered_members(self):
        earliest, first, last = renard_tables.TABLES
        self.assertEqual(renard_tables.TABLES[earliest], renard_tables.TABLES[first])
        self.assertIn("Preferred_number&oldid=721221223", renard_tables.source(earliest))
        self.assertIn("Renard_series&oldid=1240794561", renard_tables.source(first))
        with self.assertRaises(ValueError):
            renard_tables.source(0)
        with self.assertRaisesRegex(ValueError, "column mismatch"):
            renard_tables.verify(earliest, self.page(earliest).replace("3.35", "3.34"))
        old = self.page(first)
        for rev, (_, digest) in renard_tables.TABLES.items():
            self.assertEqual(renard_tables.verify(rev, self.page(rev)), digest)
        for wrong in (self.page(last), old.replace("5.75", "5.80"), old.replace("1.03", "1.09"),
                      old.replace("1.00", "1.01"), old.replace("9.75", ""), old.replace("R80", "R40")):
            with self.assertRaises(ValueError):
                renard_tables.verify(first, wrong)

    def test_decade_wrap_and_strict_edges(self):
        for table, middle in ((cases.AUGUST_2024, 5750), (cases.DECEMBER_2026, 5800)):
            for key, result in ((1000, (975, 1030)), (1030, (975, 1090)), (9750, (9250, 10300)),
                                (9751, (9750, 10300)), (middle - 1, (5450, middle)),
                                (middle, (5450, 6150)), (middle + 1, (middle, 6150))):
                self.assertEqual(cases.interval(table, key), result)

    def test_each_selection_records_a_single_identifier_and_checks_both_predicates(self):
        count = compared = 0
        clients = stable_client.ordinary(cases.archived(driver=True))
        for (name, keys), plan, app in zip(cases.candidates(), cases.archived(driver=False), clients, strict=True):
            self.assertEqual(len(plan.steps), len(keys) + 2)
            self.assertEqual(plan.steps[0].request["documents"], cases.records(*keys))
            for p in (plan, app):
                self.assertTrue(run.independent_tail(p, 2))
                self.assertFalse(run.independent_tail(p, 1))
                self.assertFalse(run.independent_tail(replace(p, steps=p.steps[:-1]), 2))
            for i, (key, wire, call) in enumerate(zip(keys, plan.steps[1:-1], app.steps[1:-1], strict=True)):
                count += 1
                pipeline = wire.request["pipeline"]
                self.assertEqual(pipeline[0], {"$match": {"_id": i}})
                self.assertEqual(call.request["pipeline"], pipeline)
                actual = cases.interval(cases.AUGUST_2024, key)
                other = cases.interval(cases.DECEMBER_2026, key)
                result = [{"_id": dict(zip(("min", "max"), actual)), "count": 1, "members": [i]}]
                rows = wire.expect.fields["cursor"].fields["firstBatch"]
                self.assertTrue(same_pattern(rows, call.expect.fields["rows"]))
                check(rows, result, {})
                with self.assertRaises(Violation):
                    check(rows, [{**result[0], "members": [i + 1]}], {})
                self.assertEqual(bool(wire.review), actual != other)
                self.assertEqual(bool(getattr(call, "review", None)), actual != other)
                if actual != other:
                    compared += 1
                    alternative = wire.review.expect.fields["cursor"].fields["firstBatch"]
                    self.assertTrue(same_pattern(alternative, call.review.expect.fields["rows"]))
                    self.assertEqual(call.expect.fields["events"], call.review.expect.fields["events"])
                    with self.assertRaises(Violation):
                        check(alternative, result, {})
                    result[0]["_id"] = dict(zip(("min", "max"), other))
                    check(alternative, result, {})
                    with self.assertRaises(Violation):
                        check(rows, result, {})
            self.assertEqual(plan.steps[-1].command, "find")
        self.assertEqual((count, compared), (243, 16))
