import unittest

from mongo80 import bulk_upserts as cases
from mongo80.bulk import Bulk
from mongo80.terms import Long, Unsupported


class MultiUpserts(unittest.TestCase):
    def test_per_index_counts_and_summary_have_distinct_meanings(self):
        for h in cases.clients():
            calls = [s for s in h.steps if s.command == "bulkWrite"]
            for call, counts in zip(calls, [(0, 0, 3), (1, 1, 1), (2, 0, 0), (4, 2, 0), (4, 0, 0)]):
                result = call.expect.fields["result"]
                self.assertIn("client.bulk_multi_upsert", call.rules)
                for key, n in zip(("matchedCount", "modifiedCount", "upsertedCount"), counts):
                    self.assertIs(type(result[key]), Long)
                    self.assertEqual(result[key], n)
                if call.request["verboseResults"]:
                    entries = result["updateResults"]
                    self.assertEqual(sum(d["matchedCount"] for d in entries.values()), counts[0] + counts[2])
                    self.assertEqual(sum(d["modifiedCount"] for d in entries.values()), counts[1])
                    self.assertEqual(sum("upsertedId" in d for d in entries.values()), counts[2])
                else:
                    self.assertNotIn("updateResults", result)
            self.assertEqual(len(calls), 5 if calls[0].request["ordered"] else 3)

    def test_keep_indexes_through_continuation(self):
        first, more, *rest = next(cases.histories()).steps
        self.assertEqual(first.expect.fields["nUpserted"], 3)
        self.assertEqual(first.expect.fields["nMatched"], 0)
        initial = first.expect.fields["cursor"].fields["firstBatch"]
        tail = more.expect.fields["cursor"].fields["nextBatch"]
        self.assertEqual([(m.fields["idx"], m.fields["n"], m.fields["upserted"]["_id"])
                          for m in initial + tail], [(0, 1, 7), (1, 1, 7), (2, 1, 9)])
        self.assertEqual(rest[0].expect.fields["cursor"].fields["firstBatch"],
                         [{"_id": 7, "v": 1}, {"_id": 9, "v": 3}])

    def test_leave_overlapping_and_undetermined_writes_out_of_domain(self):
        item = next(cases.rounds(False))[0]
        for batch, ordered in (([item, item], False), ([{**item, "filter": {}}], True),
                               ([{**item, "updateMods": {"v": 2}}], True)):
            model = Bulk("batch", ("one",))
            with self.assertRaises(Unsupported):
                model.issue(batch, ordered=ordered)
            self.assertFalse(model.states)
            self.assertFalse(model.steps)
