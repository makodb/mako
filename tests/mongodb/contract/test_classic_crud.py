import unittest

import conditional
import published_classic_crud as audit
import sources
from mongo80 import classic_crud as m, classic_live as local, queryable as q
from mongo80.terms import Unsupported, Violation, check


class ClassicCRUD(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")

    def test_contracts_and_local_counterparts(self):
        rows = [row for row in sources.rows("conditional") if row["model"] == "classic_crud"]
        self.assertEqual(rows, list(audit.cases(self.inputs)))
        self.assertEqual(len(rows), 36)
        self.assertEqual(sum(len(list(conditional.operation_sites(row))) for row in rows), 169)
        links = [row["explicitHistory"] for row in rows if row.get("explicitCheck") == "classicCRUD"]
        plans = {plan.name: plan for plan in local.histories(self.inputs)}
        self.assertEqual((len(links), len(plans)), (26, 26))
        bypass = "qe-" + m.Case(m.BYPASS).label
        self.assertEqual(links.count(bypass), 2)
        self.assertEqual(set(plans), {*links, bypass + "-mapped"})
        for name, plan in plans.items():
            calls = [step.request["api"] for step in plan.steps]
            self.assertEqual(q.OPTS + "set_schema_map" in calls, name == bypass + "-mapped")
            self.assertNotIn(q.OPTS + "set_bypass_query_analysis", calls)
            if "missingkey" not in name:
                self.assertIn(q.OPTS + "set_bypass_auto_encryption", calls)

    def test_update_transformations(self):
        self.assertEqual(m.Case(m.UPDATE, 2).after(), [{"_id": 1}])
        self.assertEqual(m.Case(m.UPDATE, 3).after(), [{"_id": 1, m.EQUIVALENT: "string0"}])
        self.assertEqual(m.Case(m.REPLACE).after(), [m.row(1, 1, random="abc")])
        self.assertEqual(m.Case(m.MANY).after(), [m.row(i, 2, random="abc") for i in (1, 2)])
        self.assertEqual(m.Case(m.BULK).after(), [m.row(1, 1, random="abc")])
        self.assertEqual(m.Case(m.DELETE).after(), [m.row(2, 1)])
        self.assertEqual(m.Case(m.DELETE, 1).after(), [])
        self.assertEqual(m.Case(m.BYPASS).raw(["encoded"], None),
                         [{"_id": 1, m.FIELD: "encoded"}, m.row(2, 0)])

    def test_rejections_preserve_initial_state(self):
        for case in m.cases():
            if case.rejected:
                self.assertEqual(case.before(), case.after())
                if case.file != m.MISSING:
                    with self.assertRaises(Unsupported):
                        local.program(case, self.inputs)
            if case.random_query:
                with self.assertRaises(Unsupported):
                    case.encrypted_query(["zero", "one"])
        for args in ((m.AGG, 0), (m.UPDATE, 6), (m.BASIC, True), (m.BULK, -1)):
            with self.assertRaises(Unsupported):
                m.Case(*args)

    def test_update_counts_and_selector_are_bound(self):
        values = ["zero", "one", "two"]
        step = local.write(m.Case(m.MANY), values)
        reply = step.expect.fields["reply"]
        good = {"matchedCount": 2, "modifiedCount": 2, "upsertedCount": 0}
        check(reply, good, {})
        for wrong in (dict(good, matchedCount=1), dict(good, modifiedCount=0), dict(good, upsertedId=1)):
            with self.assertRaises(Violation):
                check(reply, wrong, {})
        self.assertEqual(step.request["filter"], {m.FIELD: {"$in": values[:2]}})
        self.assertEqual(step.request["update"]["$set"][m.FIELD], "two")
