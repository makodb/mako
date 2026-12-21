from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import retention as ttl
from mongo80.terms import Long, Millis, NamespaceIn, Violation, check, ok
import wire


def reply(pattern):
    cursor = pattern.fields["cursor"].fields
    ns = cursor["ns"]
    if type(ns) is NamespaceIn:
        ns = ns.database + "." + ns.collections[0]
    return {"ok": 1, "cursor": {"ns": ns, "id": Long(0), "firstBatch": cursor["firstBatch"]}}


class RetentionTests(unittest.TestCase):
    def test_validity_depends_on_server_clock(self):
        step = ttl.clock()
        check(step.expect, {"ok": 1, "localTime": Millis(ttl.WINDOW.low + 1)}, {})
        for wrong in (Millis(ttl.WINDOW.low), Millis(ttl.WINDOW.high), ttl.WINDOW.low + 1):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "localTime": wrong}, {})
        self.assertEqual(ttl.earliest(["old", ttl.FRESH, ttl.OLD]), ttl.OLD.value)
        self.assertIsNone(ttl.earliest(["old", 1000]))

    def test_pending_allows_only_the_exact_earlier_batch(self):
        waits = [s for s in ttl.schedule().steps if s.pending]
        self.assertEqual(len(waits), 3)
        for step in waits:
            old, new = reply(step.pending), reply(step.expect)
            with patch.object(wire.time, "sleep"), patch.object(wire, "observe", side_effect=[old, new]) as observe:
                wire.exchange(None, 1, step, {})
                self.assertEqual(observe.call_count, 2)
            for bad in ({"ok": 0}, {"ok": 1, "cursor": {**new["cursor"], "firstBatch": []}},
                        {"ok": 1, "cursor": {**old["cursor"], "ns": "another.namespace"}}):
                with patch.object(wire, "observe", return_value=bad) as observe:
                    with self.assertRaises(Violation):
                        wire.exchange(None, 1, step, {})
                    observe.assert_called_once()

    def test_clustered_identifier_is_the_expiration_date(self):
        setup, monitor, survivors, pair = ttl.date_keys()
        off, active = [s.request for s in setup if s.command == "create"]
        self.assertNotIn("expireAfterSeconds", off)
        self.assertEqual(active["expireAfterSeconds"], ttl.SECONDS)
        self.assertIn("retention.clustered", monitor.rules)
        self.assertEqual(reply(survivors.expect)["cursor"]["firstBatch"], [{"_id": ttl.FRESH, "quantity": 2}])
        self.assertEqual([r["_id"] for r in reply(pair.expect)["cursor"]["firstBatch"]], [ttl.OLD, ttl.FRESH])
        self.assertNotEqual(survivors.request["find"], pair.request["find"])
        self.assertTrue(all(s.command != "createIndexes" for s in setup))

    def test_timeout_does_not_establish_removal(self):
        step = next(s for s in ttl.schedule().steps if s.pending)
        with patch.object(wire, "observe", return_value=reply(step.pending)), \
                patch.object(wire.time, "monotonic", side_effect=[100, 220]):
            with self.assertRaisesRegex(TimeoutError, "TTL removal"):
                wire.exchange(None, 1, step, {})

    def test_no_substitute_wait_or_missing_disabled_control(self):
        plan = ttl.schedule()
        self.assertIn("retention.off", plan.steps[-2].rules)
        changed = tuple(replace(s, pending=ok()) if s.pending else s for s in plan.steps)
        for bad in (changed, plan.steps[:-2]):
            with self.assertRaisesRegex(ValueError, "TTL removal wait"):
                contract.validate([replace(plan, steps=bad)], contract.rulebook())
