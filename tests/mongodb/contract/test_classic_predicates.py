import unittest

from mongo80 import classic as c, classic_predicates as p, classic_storage as storage, queryable as q
from mongo80.terms import Long, Violation, check
import conditional
import published_classic_predicates as audit
import sources


class EncryptionRestrictions(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_only_marked_controls_are_runnable(self):
        rows = [r for r in sources.rows("conditional") if r["model"] == "classic_restrictions"]
        self.assertEqual(rows, list(audit.cases(self.inputs)))
        self.assertEqual(len(rows), 27)
        self.assertEqual(sum(len(list(conditional.operation_sites(row))) for row in rows), 72)
        plans = {program.name for program in p.histories(self.inputs)}
        plans.update(storage.program(i, self.inputs).name for i in storage.SELECTION)
        plans.add(storage.schema_control(False).name)
        self.assertEqual({row["controlHistory"] for row in rows}, plans)
        self.assertFalse(any("explicitHistory" in row for row in rows))
        self.assertEqual(sum(len(row["controlOperations"]) for row in rows), 40)
        for row in rows:
            if row["suite"].endswith("badSchema.json"):
                self.assertEqual(row["outcome"][0]["documents"], [])

    def test_non_array_rejection_is_separate_from_automatic_text(self):
        op = p.change("array")
        error = op.expect.fields["error"]
        check(error, {"domain": "server", "code": 2, "message": p.NON_ARRAY}, {})
        with self.assertRaises(Violation):
            check(error, {"domain": "server", "code": 2, "message": p.ARRAY}, {})
        item = op.expect.fields["reply"].fields["writeErrors"][0]
        with self.assertRaises(Violation):
            check(item, {"index": 1, "code": 2, "errmsg": p.NON_ARRAY}, {})

    def test_update_one_accepts_either_target_but_preserves_encrypted_values(self):
        initial = p.initial(self.inputs)
        expected = p.after("$mul", initial).expect.fields["reply"]

        def verify(rows):
            check(expected, {"ok": 1, "cursor": {"id": Long(0), "ns": q.NAMESPACE, "firstBatch": rows}}, {})

        first, second = [dict(row, unencrypted=0) for row in initial]
        verify([first, initial[1]])
        verify([second, initial[0]])
        for rows in ([first, second], initial, [dict(first, **{c.FIELD: second[c.FIELD]}), initial[1]]):
            with self.assertRaises(Violation):
                verify(rows)
