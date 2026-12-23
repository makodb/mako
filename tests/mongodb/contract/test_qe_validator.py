import unittest

from mongo80 import qe_validator as v, queryable as q
from mongo80.terms import Violation, check
import published_qe_validator as audit
import sources


class ValidatorTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_all_declared_cases_with_and_without_automatic_errors(self):
        entries = [c for c in sources.rows("conditional") if c["model"] == "qe_validator"]
        self.assertEqual(entries, list(audit.cases(self.inputs)))
        self.assertEqual(len(entries), 14)
        self.assertCountEqual([c["explicitHistory"] for c in entries if "explicitHistory" in c],
                              [p.name for p in v.histories(self.inputs)])
        for entry in entries:
            if "explicitHistory" not in entry:
                self.assertEqual(entry["operations"][-1]["expectError"], {"errorContains": v.MESSAGE})

    def test_invalid_comparisons_never_reach_the_bypass_client(self):
        for family in (v.QUERYABLE, v.CLASSIC):
            for i in (1, 3, 5):
                e = v.Example(family, i)
                self.assertTrue(e.rejected())
                with self.assertRaises(ValueError):
                    e.program(self.inputs)

    def test_collection_and_index_readback(self):
        for family in (v.QUERYABLE, v.CLASSIC):
            for i in (0, 2, 4):
                e = v.Example(family, i)
                plan = e.program(self.inputs)
                self.assertEqual(plan.steps[-1].request["clientSlot"], 1)
                mode = "encryptedFieldsMap" if e.mapped else "schemaMap"
                opts, = [s.request[mode] for s in plan.steps if mode in s.request]
                self.assertEqual(opts, e.options()[mode])
                if i == 4:
                    indexes = plan.steps[-1].expect.fields["rows"]
                    self.assertEqual(len(indexes.members), 3 if e.mapped else 2)
                    partial = indexes.members[1]
                    check(partial, e.index_model(), {})
                    with self.assertRaises(Violation):
                        check(partial, dict(e.index_model(), partialFilterExpression={q.INDEXED: "foo"}), {})
                else:
                    row = plan.steps[-1].expect.fields["rows"].members[-1]
                    with self.assertRaises(Violation):
                        check(row, {"name": e.coll, "options": {}}, {})
