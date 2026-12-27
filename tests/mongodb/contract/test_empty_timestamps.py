import unittest

from mongo80 import empty_timestamps as zero
from mongo80.terms import Kind, Timestamp, Violation, check


def batch(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class EmptyTimestamps(unittest.TestCase):
    def test_postimage_is_correlated_with_the_actual_read(self):
        for enabled in (False, True, None):
            for form in zero.FORMS:
                for upsert in (False, True):
                    write, read = zero.update("findAndModify", form, upsert, enabled).steps[-2:]
                    self.assertEqual(write.request.get(zero.OPTION), enabled)
                    status = {"n": 1, "updatedExisting": not upsert}
                    if upsert:
                        status["upserted"] = 1
                    stamp = Timestamp(3) if not enabled and form == "replace" else zero.ZERO
                    row = {"_id": 1, "a": stamp}
                    env = {}
                    check(write.expect, {"ok": 1, "lastErrorObject": status, "value": row}, env)
                    check(batch(read), [row], env)
                    for wrong in (Timestamp(5), stamp.value):
                        with self.assertRaises(Violation):
                            check(batch(read), [{**row, "a": wrong}], env)

    def test_bulk_encodes_actual_empty_timestamps_and_predicts_their_positions(self):
        for enabled in (False, True, None):
            _, command, read = zero.multi(enabled).steps
            self.assertEqual(command.sequence, ("ops", "nsInfo"))
            self.assertEqual(command.request.get(zero.OPTION), enabled)
            first, *rest = command.request["ops"]
            self.assertEqual(first["document"]["a"], zero.ZERO)
            for i, entry in enumerate(rest):
                form = zero.FORMS[i // 2]
                self.assertEqual(entry["updateMods"], zero.change(form, zero.ZERO))
            rows = batch(read)
            self.assertEqual([i for i, row in enumerate(rows, 1) if row["a"] is Kind.LOGICAL_TIME],
                             [] if enabled else [1, 2, 3])
            self.assertEqual([row["a"] for row in rows[3:]], [zero.ZERO] * 4)

    def test_time_series_and_identifier_exceptions(self):
        for enabled in (True, False):
            _, first, _, last = zero.identifier(enabled).steps
            for read in (first, last):
                self.assertEqual(batch(read)[0]["_id"], zero.ZERO)
            _, _, before, _, after = zero.series(enabled).steps
            self.assertEqual([r["meta"] for r in batch(before)], [zero.ZERO, 2])
            self.assertTrue(all(r["a"] == r["meta"] == zero.ZERO for r in batch(after)))
