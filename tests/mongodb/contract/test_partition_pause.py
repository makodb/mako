from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import run
import wire
from mongo80 import owners, partition_drain, partition_pause as model, replica
from mongo80.terms import Long, Unsupported, Violation, check
from test_partition_distribution import metrics


def status(n):
    return {"ok": 1, "mode": "full", "inBalancerRound": False, "numBalancerRounds": Long(n)}


class PauseTests(unittest.TestCase):
    def test_wait_requires_strict_advancement_in_running_mode(self):
        env = {}
        for i in (0, 1):
            _, bind, poll, _, stopped = model.observed(i)
            n = 5 + i
            check(bind.expect, status(n), env)
            check(poll.pending, status(n), env)
            check(poll.expect, status(n + 2), env)
            check(stopped.expect, {**status(n + 1), "mode": "off"}, env)
            for invalid in (status(n - 1), {**status(n), "mode": "off"},
                            {**status(n), "numBalancerRounds": True}, {**status(n), "inBalancerRound": 0}):
                for predicate in (poll.expect, poll.pending):
                    with self.assertRaises(Violation):
                        check(predicate, invalid, dict(env))
            with self.assertRaises(Violation):
                check(poll.expect, status(n), env)
            with self.assertRaises(Violation):
                check(poll.pending, status(n + 1), env)

    def test_no_restart_of_poll_budget(self):
        _, bind, poll, _, _ = model.observed(0)
        env = {}
        check(bind.expect, status(0), env)
        with patch("wire.observe", return_value=status(0)), patch("wire.time.sleep"), \
                patch("wire.time.monotonic", side_effect=[0, 60, 120]), \
                self.assertRaisesRegex(TimeoutError, "balancer round"):
            wire.exchange(None, 1, poll, env)

    def test_stays_split_until_every_exclusion_is_released(self):
        for order in model.ORDERS:
            plan = model.program(order)
            switches = [s.request for s in plan.steps if model.HOLD in s.rules]
            self.assertEqual([s.get("enableBalancing", s.get("allowMigrations")) for s in switches],
                             [False] * len(order) + [True] * len(order))
            self.assertEqual([next(iter(s)) for s in switches],
                             ["setAllowMigrations" if k == model.MIGRATE else "configureCollectionBalancing"
                              for k in (*order, *order)])
            self.assertEqual([s for s in plan.steps if s.pending],
                             [*(s for i in range(len(order)) for s in model.observed(i) if s.pending),
                              partition_drain.migrated("both")])
            *before, after = [metrics(s) for s in plan.steps if "distribution.uniform" in s.rules]
            self.assertEqual(len(before), len(order))
            for state in before:
                self.assertEqual(state["config"]["numOwnedDocuments"], 5)
                self.assertEqual(state["east"]["numOwnedDocuments"], 6)
                self.assertEqual(state["config"]["numOrphanedDocs"], 0)
            self.assertEqual(after["east"]["numOwnedDocuments"], 11)
            self.assertEqual(after["config"]["numOrphanedDocs"], 5)
        for bad in ((), ("migrate", "migrate"), ("other",)):
            with self.assertRaises(Unsupported):
                model.program(bad)

    def test_isolation_restart_and_substitution(self):
        plans = [*model.histories(), model.recovery()]
        setup = owners.bootstrap()
        self.assertEqual(list(run.deployments([setup, *plans])), [(replica.SHARDS, [setup, p]) for p in plans])
        plan = plans[-1]
        index, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        self.assertEqual(plan.steps[index].preserve, ("partitionId",))
        self.assertEqual(sum(model.HOLD in s.rules for s in plan.steps[:index]), 2)
        self.assertFalse(any(model.ROUND in s.rules for s in plan.steps[:index]))
        changed = replace(plan, steps=tuple(s for s in plan.steps if model.ROUND not in s.rules))
        with self.assertRaisesRegex(ValueError, "two-shard"):
            contract.validate([changed], contract.rulebook())
