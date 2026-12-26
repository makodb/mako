"""Track a ready deletion task through a server deadline and final cleanup."""

from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import contract
from mongo80 import dedicated_auto as m, partition_drain as drain
from mongo80.terms import Binary, BsonLimit, Long, Millis, Violation, check
import wire


COLLECTION = Binary(b"c" * 16, 4)
MIGRATION = Binary(b"m" * 16, 4)


def reply(*rows):
    cursor = {"firstBatch": list(rows), "id": Long(0), "ns": "config.rangeDeletions"}
    return {"ok": 1.0, "cursor": cursor}


def task():
    return {"_id": MIGRATION, "nss": m.NAMESPACE, "collectionUuid": COLLECTION, "donorShardId": "config",
            "whenToClean": "delayed", "numOrphanDocs": Long(4),
            "range": {"min": {"_id": BsonLimit.MIN_KEY}, "max": {"_id": BsonLimit.MAX_KEY}}}


class DeletionCases(unittest.TestCase):
    def test_schedule(self):
        h = m.program("watched")
        phases = [s for s in h.steps if m.TASK in s.rules]
        self.assertEqual(phases, [m.deletion_task(k) for k in ("absent", "ready", "retained", "absent")])
        self.assertTrue(all(s.on_member for s in phases))
        self.assertEqual(phases[1].request["filter"], {"collectionUuid": m.UUID, "pending": {"$exists": False}})
        self.assertEqual(phases[2].request["filter"], {"collectionUuid": m.UUID})
        start = h.steps.index(m.moved())
        self.assertLess(h.steps.index(phases[0]), start)
        short = m.bounded_wait()
        self.assertTrue(short.on_member)
        self.assertEqual(short.request["maxTimeMS"], 1000)
        self.assertEqual(h.steps[start+1:start+5], (phases[1], short, phases[2], m.check_window(15)))
        self.assertEqual(h.steps[start+5].request[m.DELAY], 240)
        self.assertEqual(h.steps[start+7].command, "cleanupOrphaned")
        self.assertNotIn("maxTimeMS", h.steps[start+7].request)
        self.assertEqual(h.steps[start+11:start+13], (phases[-1], m.check_window(240)))
        self.assertFalse(any(m.TASK in s.rules for s in m.program("cleanup").steps))

    def test_task_lifetime(self):
        env = {m.UUID.name: COLLECTION}
        record = task()
        ready, retained, absent = map(m.deletion_task, ("ready", "retained", "absent"))
        check(absent.expect, reply(), env)
        with patch("wire.observe", side_effect=[reply(), reply(record)]), patch("wire.time.sleep"):
            wire.exchange(None, 1, ready, env)
        self.assertEqual(env[m.TASK_ID.name], MIGRATION)
        check(retained.expect, reply(record), env)
        for wrong in ({"_id": COLLECTION}, {"collectionUuid": MIGRATION}, {"pending": True},
                      {"pending": False}, {"nss": "wrong.items"}, {"whenToClean": "now"},
                      {"numOrphanDocs": 3}, {"donorShardId": "east"}, {"range": {}}):
            with self.assertRaises(Violation):
                check(retained.expect, reply({**record, **wrong}), env)
        for wrong in (reply(), reply(record, record)):
            with self.assertRaises(Violation):
                check(retained.expect, wrong, env)
        with self.assertRaises(Violation):
            check(absent.expect, reply(record), env)
        malformed = reply({**record, "pending": True})
        with patch("wire.observe", return_value=malformed) as observe, self.assertRaises(Violation):
            wire.exchange(None, 1, ready, {m.UUID.name: COLLECTION})
        observe.assert_called_once()

    def test_server_timeout_and_windows(self):
        step = m.bounded_wait()
        check(step.expect, {"ok": 0.0, "code": 50, "errmsg": "expired"}, {})
        for wrong in ({"ok": 1}, {"ok": 0, "code": 9, "errmsg": "bad option"}, {"ok": 0, "code": 50.0}):
            with self.assertRaises(Violation):
                check(step.expect, wrong, {})
        with patch("wire.receive", side_effect=TimeoutError), self.assertRaises(TimeoutError):
            wire.completion(Mock(), 1, step)
        env = {"beforeMigration": Millis(2000)}
        for seconds in (15, 240):
            limit = 2000 + seconds * 1000
            window = m.check_window(seconds).expect
            check(window, {"ok": 1.0, "localTime": Millis(limit - 1)}, env)
            for ms in (1999, limit):
                with self.assertRaises(Violation):
                    check(window, {"ok": 1, "localTime": Millis(ms)}, env)

    def test_only_the_left_interval_is_pending_cleanup(self):
        env = {m.UUID.name: COLLECTION}
        record = {**task(), "nss": drain.NAMESPACE, "numOrphanDocs": Long(2),
                  "range": {"min": {"_id": BsonLimit.MIN_KEY}, "max": {"_id": 0}}}
        ready, retained, absent = map(drain.left_task, ("ready", "retained", "absent"))
        check(ready.expect, reply(record), env)
        check(retained.expect, reply(record), env)
        for wrong in ({"_id": COLLECTION}, {"nss": m.NAMESPACE}, {"numOrphanDocs": 4},
                      {"range": task()["range"]}, {"pending": True}):
            with self.assertRaises(Violation):
                check(retained.expect, reply({**record, **wrong}), env)
        plan = drain.program("left", indexed=True, cleanup=True)
        self.assertEqual([s for s in plan.steps if drain.TASK in s.rules], [absent, ready, retained, absent])
        index = plan.steps.index(ready)
        self.assertEqual(plan.steps[index-1], drain.migrated("left"))
        self.assertEqual(plan.steps[index+1:index+4],
                         (drain.short_wait(), retained, m.check_window(m.SECONDS, rule=drain.WINDOW)))
        self.assertEqual(plan.steps[index+4].request[m.DELAY], 240)
        self.assertEqual(plan.steps[index+10:index+12], (absent, m.check_window(240, rule=drain.WINDOW)))
        changed = replace(plan, steps=tuple(m.deletion_task("ready") if s == ready else s for s in plan.steps))
        with self.assertRaisesRegex(ValueError, "two-shard|wait"):
            contract.validate([changed], contract.rulebook())

    def test_unregistered_wait_is_rejected(self):
        h = m.program("watched")
        modified = replace(m.deletion_task("ready"), on_member=False)
        changed = replace(h, steps=tuple(modified if s == m.deletion_task("ready") else s for s in h.steps))
        with self.assertRaisesRegex(ValueError, "two-shard|wait|maintenance"):
            contract.validate([changed], contract.rulebook())
