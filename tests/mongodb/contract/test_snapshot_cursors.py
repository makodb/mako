import unittest

from mongo80 import exchange, snapshot_cursors as snapshots
from mongo80.terms import Long, Timestamp, Violation, check


class SnapshotCursors(unittest.TestCase):
    def test_getmore_preserves_the_original_position_and_contents(self):
        for op in ("aggregate", "find"):
            case = snapshots.snapshot(op, "replica")
            first, update, index, more, listing, fresh, historical = case.steps[1:]
            self.assertEqual(listing.command, "listIndexes")
            self.assertEqual(len(listing.expect.fields["cursor"].fields["firstBatch"].members), 2)
            self.assertEqual((update.command, index.command, more.command), ("update", "createIndexes", "getMore"))
            env = {"written": Timestamp(3)}
            opened = {"ns": case.name + ".records", "firstBatch": snapshots.ROWS[:5],
                      "id": Long(7), "atClusterTime": Timestamp(4)}
            check(first.expect, {"ok": 1, "cursor": opened}, env)
            batch = {"ns": opened["ns"], "nextBatch": snapshots.ROWS[5:],
                     "id": Long(0), "atClusterTime": Timestamp(4)}
            check(more.expect, {"ok": 1, "cursor": batch}, env)
            for change in ({"atClusterTime": Timestamp(5)}, {"nextBatch": snapshots.UPDATED[5:]},
                           {"partialResultsReturned": True}, {"invalidated": True}, {"id": 0}):
                with self.assertRaises(Violation):
                    check(more.expect, {"ok": 1., "cursor": {**batch, **change}}, env)
            self.assertEqual(historical.request["readConcern"]["atClusterTime"], snapshots.SEED)
            self.assertEqual(fresh.expect.fields["cursor"].fields["firstBatch"], snapshots.UPDATED)

    def test_conflict_is_limited_to_reopening_an_untracked_pre_ddl_snapshot(self):
        for op in ("find", "aggregate"):
            for tracked in (True, False):
                steps = snapshots.snapshot(op, "router", sharded=tracked).steps
                historical = [s for s in steps if s.request.get("readConcern", {}).get("atClusterTime")]
                self.assertEqual(len(historical), 1 if tracked else 2)
                index = next(i for i, s in enumerate(steps) if s.command == "createIndexes")
                if tracked:
                    self.assertIsNone(historical[0].review)
                    self.assertGreater(steps.index(historical[0]), index)
                    continue
                before, after = historical
                self.assertEqual(before.request, after.request)
                self.assertLess(steps.index(before), index)
                self.assertGreater(steps.index(after), index)
                check(after.expect, {"ok": 0., "code": 246, "errmsg": "conflict"}, {})
                with self.assertRaises(Violation):
                    check(after.review.expect, {"ok": 0., "code": 246}, {})
                self.assertIn("snapshot.batches", steps[-1].rules)

    def test_metadata_and_exchange_cannot_share_response_shapes(self):
        plan = snapshots.metadata()
        for step in plan.steps[-2:]:
            bare = {"ok": 1., "cursor": {"id": Long(0), "ns": "d.c", "firstBatch": []}}
            check(step.expect, bare, {})
            with self.assertRaises(Violation):
                check(step.expect, {**bare, "cursors": []}, {})
        opened = next(s for s in exchange.consumers("check", "broadcast").steps if s.command == "aggregate")
        item = opened.expect.fields["cursors"][0].fields["cursor"]
        cursor = {"ns": "exchange_check.records", "id": Long(7), "firstBatch": []}
        check(item, cursor, {})
        check(item, {**cursor, "type": "results"}, {})
        with self.assertRaises(Violation):
            check(item, {**cursor, "type": "meta"}, {})
