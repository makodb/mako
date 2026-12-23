from copy import deepcopy
import unittest

import conditional
from mongo80 import qe_crud as c, qe_range as r, queryable as q
from mongo80.terms import Binary, Violation, check
import published_qe_crud as audit
import sources


class RangeCRUDTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.programs = {p.name: p for p in c.histories(cls.inputs)}

    def test_source_links_and_published_vectors(self):
        records = [item for item in sources.rows("conditional") if item["model"] == "qe_crud"]
        self.assertTrue(conditional.identical(records, list(audit.cases(self.inputs))))
        self.assertEqual(len(records), 35)
        self.assertCountEqual([item["explicitHistory"] for item in records], self.programs)
        self.assertTrue(all(len(list(conditional.operation_sites(item))) == 10 for item in records))
        for item in records:
            name = item["explicitHistory"]
            self.assertEqual(item["requires"], ["automaticQueryAnalysis"])
            self.assertEqual(self.programs[name].steps[-3].command,
                             item["expectEvents"][0]["events"][-1]["commandStartedEvent"]["commandName"])
        changed = deepcopy(self.inputs)
        changed[0]["rangeVectors"]["Int"]["tags"][0].reverse()
        with self.assertRaises(ValueError):
            list(audit.cases(changed))

    def test_decrypted_storage_and_updates(self):
        for action in c.ACTIONS:
            d = r.WholeValues("DecimalPrecision")
            program = self.programs["qe-" + c.name(d, action)]
            op, plain, app = program.steps[-3:]
            result, state = c.effects(d, action)
            if action == "FindOneAndUpdate":
                self.assertEqual(op.expect.fields["reply"].fields["value"].fields, d.doc(1))
            elif action == "Delete":
                self.assertEqual(result, {"deletedCount": 1})
            elif action == "Update":
                self.assertEqual(result, {"matchedCount": 1, "modifiedCount": 1, "upsertedCount": 0})
            self.assertEqual(plain.request["clientSlot"], 1)
            self.assertNotIn("clientSlot", app.request)
            tags = c.fixture(self.inputs, d)
            rows = [{"_id": i, d.path: Binary(b"encrypted", 6), q.SAFE: tags[n]} for i, n in state.items()]
            observed = plain.expect.fields["rows"]
            check(observed, rows, {})
            wrong = {**rows[0], q.SAFE: list(reversed(rows[0][q.SAFE]))}
            with self.assertRaises(Violation):
                check(observed, [wrong, *rows[1:]], {})
            plaintext = [{"_id": i, d.path: d.value(n)} for i, n in state.items()]
            check(app.expect.fields["rows"], plaintext, {})
            if action in ("Delete", "Update", "FindOneAndUpdate"):
                with self.assertRaises(Violation):
                    check(app.expect.fields["rows"], [d.doc(0), d.doc(1)], {})

    def test_wrong_subtype_and_truncated_tag(self):
        d = r.WholeValues("Long")
        for change in ({"subType": "06"}, {"base64": "YQ=="}):
            bad = deepcopy(self.inputs)
            bad[0]["rangeVectors"][d.name]["tags"][0][0]["$binary"].update(change)
            with self.assertRaises(ValueError):
                c.fixture(bad, d)
