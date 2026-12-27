from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import expiry, replica
from mongo80.terms import Kind, Long, Millis, Ref, Unsupported, Violation, WallDelay, check
import run
import wire


class ExpiryTests(unittest.TestCase):
    def setUp(self):
        self.wait = expiry.storage(pending=True)
        self.present = {"ok": 1, "count": 1, "ns": "config.system.preimages"}

    def test_only_one_image_can_remain_pending(self):
        with patch.object(wire.time, "sleep"), patch.object(wire, "observe", side_effect=[
                self.present, {**self.present, "count": Long(0)}]) as poll:
            wire.exchange(None, 1, self.wait, {})
            self.assertEqual(poll.call_count, 2)
        for delta in ({"ns": "user.system.preimages"}, {"count": -1}, {"count": 2},
                      {"count": False}, {"ok": 0}):
            with patch.object(wire, "observe", return_value={**self.present, **delta}) as poll:
                with self.assertRaises(Violation):
                    wire.exchange(None, 1, self.wait, {})
                poll.assert_called_once()

    def test_expired_wait_window_does_not_certify_cleanup(self):
        with patch.object(wire, "observe", return_value=self.present), \
                patch.object(wire.time, "monotonic", side_effect=[100, 220]):
            with self.assertRaisesRegex(TimeoutError, "pre-image purge"):
                wire.exchange(None, 1, self.wait, {})

    def test_wait_requires_this_private_deletion_history(self):
        plans = run.selected("image-expiry", None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 2)
        for profile, (first, case) in groups:
            self.assertEqual(profile, "replica")
            self.assertEqual(first, replica.bootstrap())
            self.assertIn(case, list(expiry.histories()))
        bad = [replace(self.wait, pending=None), replace(self.wait, request={"collStats": "other", "$db": "config"})]
        active = expiry.observe()
        for step in bad:
            history = replace(active, steps=tuple(step if s == self.wait else s for s in active.steps))
            with self.assertRaisesRegex(ValueError, "expiry wait"):
                contract.validate([history], contract.rulebook())

    def test_minimum_server_time_is_inclusive_and_typed(self):
        delay = WallDelay(Ref("event", Kind.WALL_TIME), 4000)
        check(delay, Millis(5000), {"event": Millis(1000)})
        for start, end in ((Millis(1000), Millis(4999)), (1000, Millis(5000)), (Millis(1000), 5000)):
            with self.assertRaises(Violation):
                check(delay, end, {"event": start})
        with self.assertRaises(Unsupported):
            WallDelay(Ref("untyped"), 4000)

    def test_event_identity_survives_image_removal(self):
        before, after, missing = [s for s in expiry.observe().steps if s.command == "getMore"]
        first, second = (s.expect.fields["cursor"].fields["nextBatch"][0].fields for s in (before, after))
        for key in ("_id", "clusterTime", "wallTime"):
            self.assertEqual(first[key].name, second[key].name)
        self.assertEqual(first["fullDocumentBeforeChange"], {"_id": 1, "value": "before"})
        self.assertIsNone(second["fullDocumentBeforeChange"])
        self.assertIn("stream.missing_image", missing.rules)

    def test_completed_purge_must_report_its_effects(self):
        rule = expiry.status(4, done=True).expect
        job = {"timeElapsedMillis": 0, "maxStartWallTimeMillis": 123, "scannedInternalCollections": 1,
               "totalPass": Long(2), "scannedCollections": Long(2), "docsDeleted": 1, "bytesDeleted": 40}

        def status(**delta):
            record = {"expireAfterSeconds": 4, "purgingJob": {**job, **delta}}
            return {"ok": 1, "changeStreamPreImages": record}

        check(rule, status(), {})
        for change in ({"totalPass": 1}, {"docsDeleted": 0}, {"bytesDeleted": 0}, {"timeElapsedMillis": -1}):
            bindings = {}
            with self.assertRaises(Violation):
                check(rule, status(**change), bindings)
            self.assertEqual(bindings, {})
