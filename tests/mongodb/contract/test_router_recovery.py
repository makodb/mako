from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import run
from mongo80 import commit_counts as counts, replica, routed_txn as model, shard_transactions as tx
from mongo80.terms import Long, Ref, Unsupported, Violation, check


def response(base, recovered=False):
    types = {}
    for name in counts.CATEGORIES:
        delta = int(recovered and name == "recoverWithToken")
        types[name] = {"initiated": Long(base + 1 + delta), "successful": Long(base + delta),
                       "successfulDurationMicros": Long(base * 100)}
    return {"ok": 1, "transactions": {"commitTypes": types}}


class RouterRecovery(unittest.TestCase):
    def test_retry_changes_only_destination_and_concern(self):
        plans = run.selected(model.HANDOFF, None)
        self.assertEqual(plans, [model.bootstrap(), *model.recoveries()])
        self.assertEqual(list(run.deployments(plans)),
                         [(replica.ROUTERS, [plans[0], plan]) for plan in plans[1:]])
        combinations = set()
        for plan in plans[1:]:
            self.assertEqual(run.selected(model.HANDOFF, plan.name), [plans[0], plan])
            statements = [s for s in plan.steps if model.TOKEN in s.rules]
            original, retry = [s for s in plan.steps if s.command == "commitTransaction"]
            self.assertTrue(all(type(s) is type(original) for s in statements))
            self.assertIsNot(type(retry), type(original))
            self.assertEqual({type(original), type(retry)}, {model.Step, model.SecondRouter})
            combinations.add((type(original), statements[0].command))
            token = statements[-1].expect.fields["recoveryToken"]
            self.assertEqual(original.request["recoveryToken"], Ref(token.name, token.kind))
            self.assertEqual(retry.request, {**original.request, "writeConcern": {"w": "majority", "wtimeout": 10000}})
            before, after = [s for s in plan.steps if s.command == "find" and "txnNumber" not in s.request]
            self.assertIs(type(before), type(original))
            self.assertIs(type(after), type(retry))
            self.assertEqual(before.expect, after.expect)
            self.assertEqual(after.expect.fields["cursor"].fields["firstBatch"], [{"_id": 1}, {"_id": 2, "v": 3}])
        self.assertEqual(len(combinations), 4)

    def test_ordinary_client_never_shares_a_counter_pair(self):
        boot = model.bootstrap()
        clients = list(model.clients(True))
        one, two = model.recoveries()[:2]
        groups = list(run.deployments([boot, one, *clients, two]))
        self.assertEqual(groups, [(replica.ROUTERS, [boot, one]), (replica.ROUTERS, [boot, two]),
                                  (replica.ROUTERS, [boot, *clients])])

    def test_per_listener_baselines_and_strict_recovery_category(self):
        env = {}
        check(counts.recovery(True, original=True).expect, response(9), env)
        check(counts.recovery(True).expect, response(4), env)
        check(counts.recovery(False, original=True).expect, response(9), env)
        with self.assertRaises(Violation):
            check(counts.recovery(False, original=True).expect, response(9, True), env)
        expect = counts.recovery(False).expect
        good = response(4, True)
        check(expect, good, env)
        with self.assertRaises(Violation):
            check(expect, response(4), env)
        for category in counts.CATEGORIES:
            for field in ("initiated", "successful", "successfulDurationMicros"):
                bad = deepcopy(good)
                info = bad["transactions"]["commitTypes"][category]
                for value in (Long(info[field] - 1), int(info[field])):
                    info[field] = value
                    with self.assertRaises(Violation):
                        check(expect, bad, env)

    def test_restarted_router_baseline_is_new_and_before_explicit_retry(self):
        self.assertEqual(len(tx.recovery()), 6)
        for plan in tx.recovery():
            opening, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
            retries = [i for i, s in enumerate(plan.steps) if tx.RETRY in s.rules]
            samples = [i for i, s in enumerate(plan.steps) if counts.RECOVER in s.rules]
            if retries:
                i, = retries
                self.assertGreater(i - 1, opening)
                self.assertEqual(samples, [i - 1, i + 1])
                self.assertEqual(plan.steps[i-1], counts.recovery(True))
                self.assertEqual(plan.steps[i+1], counts.recovery(False))
            else:
                self.assertEqual(samples, [])

    def test_schedule_rejects_mutation(self):
        plan = model.recovery(False, True)
        i, = [i for i, s in enumerate(plan.steps) if model.RECOVER in s.rules]
        retry = plan.steps[i]
        for replacement in (model.Step(**vars(retry)),
                            replace(retry, request={**retry.request, "txnNumber": Long(2)}),
                            replace(retry, request={**retry.request, "recoveryToken": {}})):
            changed = replace(plan, steps=plan.steps[:i] + (replacement,) + plan.steps[i+1:])
            with self.assertRaisesRegex(ValueError, "router recovery"):
                contract.validate([changed], contract.rulebook())
        for fn, args in ((counts.categories, (False, "unknown")), (counts.categories, (True, "singleShard")),
                         (counts.recovery, (0,)), (model.recovery, (None, True))):
            with self.assertRaises(Unsupported):
                fn(*args)
