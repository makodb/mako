"""Settings revisions must remain coherent at every observation boundary."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import run
import wire
from mongo80 import default_propagation as revisions, replica, voters
from mongo80.terms import Millis, Timestamp, Violation, check


def reply(i, cache=False):
    fields = {"ok": 1, "localUpdateWallClockTime": Millis(9000 + i)}
    if cache:
        fields["inMemory"] = True
    fields.update(defaultReadConcern={"level": ("local", "majority", "local", "available")[i]},
                  defaultWriteConcern={"w": ("majority", 2, 1, "majority")[i], "wtimeout": 5000 if i else 0},
                  defaultReadConcernSource="global" if i else "implicit",
                  defaultWriteConcernSource="global" if i else "implicit")
    if i:
        # Ordering comes from logical timestamps. Clocks can move backwards.
        fields.update(updateOpTime=Timestamp(100 + i), updateWallClockTime=Millis(10000 - i))
    return fields


class Propagation(unittest.TestCase):
    def setUp(self):
        self.plan = revisions.propagation()
        self.writes = [s for s in self.plan.steps if "defaults.revision" in s.rules]
        self.waits = [s for s in self.plan.steps if revisions.WAIT in s.rules and s.pending]
        self.env = {}
        for i, step in enumerate(self.writes, 1):
            check(step.expect, reply(i), self.env)

    def test_setter_binds_each_revision_before_getters(self):
        self.assertEqual([s.via for s in self.writes], ["primary", "primary", "right"])
        self.assertEqual(len(self.env), 6)
        start = {}
        check(self.writes[0].expect, reply(1), start)
        for change in ({"updateOpTime": Timestamp(101)}, {"updateOpTime": Timestamp(90)},
                       {"updateOpTime": 102}, {"localUpdateWallClockTime": 3},
                       {"updateWallClockTime": Timestamp(123)}, {"writeConcernError": {}}):
            with self.assertRaises(Violation):
                check(self.writes[1].expect, {**reply(2), **change}, dict(start))

    def test_previous_or_current_complete_revisions_only(self):
        self.assertEqual(len(self.waits), 12)
        for j, step in enumerate(self.waits):
            i, cache = j // 4 + 1, step.request["inMemory"]
            current, prior = reply(i, cache), reply(i - 1, cache)
            self.assertEqual(step.request["$readPreference"], {"mode": "secondary"})
            check(step.pending, prior, self.env)
            check(step.expect, {**current, "localUpdateWallClockTime": Millis(17)}, self.env)
            for field in ("defaultReadConcern", "defaultWriteConcern", "updateOpTime", "updateWallClockTime"):
                mixed = {**current, field: prior.get(field)}
                for expectation in (step.pending, step.expect):
                    with self.assertRaises(Violation):
                        check(expectation, mixed, self.env)
            with self.assertRaises(Violation):
                check(step.expect, reply(i, not cache), self.env)
            if i > 1:
                with self.assertRaises(Violation):
                    check(step.pending, reply(i - 2, cache), self.env)

    def test_poll_only_for_coherent_staleness(self):
        step = self.waits[0]
        cache = step.request["inMemory"]
        old, new = reply(0, cache), reply(1, cache)
        with patch("wire.observe", side_effect=[old, old, new]), patch("wire.time.sleep") as delay:
            wire.exchange(None, 1, step, self.env)
            self.assertEqual(delay.call_count, 2)
        with patch("wire.observe", return_value=old), patch("wire.time.monotonic", side_effect=[1, 121]):
            with self.assertRaisesRegex(TimeoutError, "defaults revision"):
                wire.exchange(None, 1, step, self.env)
        for result in ({"ok": 0}, {**new, "updateWallClockTime": Millis(999)}):
            with patch("wire.observe", return_value=result), patch("wire.time.sleep") as delay:
                with self.assertRaises(Violation):
                    wire.exchange(None, 1, step, self.env)
                delay.assert_not_called()

    def test_failed_updates_and_election_allow_no_regression(self):
        stable = [s for s in self.plan.steps if "defaults.stable" in s.rules]
        self.assertEqual(len(stable), 18)
        for j, step in enumerate(stable):
            self.assertIsNone(step.pending)
            with self.assertRaises(Violation):
                check(step.expect, reply(j // 6, step.request["inMemory"]), self.env)
        failed = [s for s in self.plan.steps if "defaults.secondary" in s.rules]
        self.assertEqual([s.via for s in failed], ["left", "right"] * 2 + ["primary", "left"])
        for step in failed:
            check(step.expect, {"ok": 0, "code": 10107, "errmsg": "not writable"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": 51301, "errmsg": "wrong endpoint"}, {})
            with self.assertRaises(Violation):
                check(step.expect, reply(1), {})
        post_election = [s for s in self.plan.steps if "defaults.election" in s.rules]
        self.assertEqual(len(post_election), 6)
        for step in post_election:
            self.assertEqual("$readPreference" in step.request, step.via != "right")
            check(step.expect, reply(2, step.request["inMemory"]), self.env)
            self.assertIsNone(step.pending)

    def test_restart_preserves_exactly_the_last_revision(self):
        h = revisions.recovery()
        boundaries = [i for i, step in enumerate(h.steps) if step.reopen_before]
        self.assertEqual(len(boundaries), 2)
        for n, index in enumerate(boundaries, 1):
            self.assertEqual(h.steps[index - 1].command, "fsync")
            self.assertEqual(h.steps[index].preserve, revisions.keys(n))
            cache, disk = h.steps[index + 1:index + 3]
            self.assertEqual([cache.request["inMemory"], disk.request["inMemory"]], [True, False])
            for read in (cache, disk):
                self.assertIn("defaults.persist", read.rules)
                self.assertEqual([r.name for r in contract.handles(read.expect)], list(revisions.keys(n)))
        self.assertEqual([s.command for s in h.steps if "defaults.apply" in s.rules], ["insert"] * 4)
        for index in boundaries:
            with self.assertRaises(ValueError):
                contract.validate([replace(h, steps=h.steps[:index - 1] + h.steps[index:])], contract.rulebook())

    def test_pinned_destination_and_fresh_deployments(self):
        groups = list(run.deployments(run.selected(revisions.SUITE, None)))
        self.assertEqual(len(groups), 2)
        self.assertIn((replica.VOTERS, [voters.bootstrap(), self.plan]), groups)
        self.assertIn(("replica", [replica.bootstrap(), revisions.recovery()]), groups)
        step = self.waits[0]
        for altered in (replace(step, via="primary"), replace(step, pending=None),
                        replace(step, pending=step.expect)):
            plan = replace(self.plan, steps=tuple(altered if s is step else s for s in self.plan.steps))
            with self.assertRaisesRegex(ValueError, "three-voter"):
                contract.validate([plan], contract.rulebook())
