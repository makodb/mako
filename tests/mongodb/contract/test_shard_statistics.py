import unittest
from copy import deepcopy
from dataclasses import replace

import contract
import run
from mongo80 import owners, replica, routing, shard_statistics as stats
from mongo80.terms import Long, Unsupported, Violation, check


def router(active=0, category=None):
    done = category is not None
    aborted = category == "abort"
    committed = done and not aborted
    opened = int(bool(active) and not done)
    data = {"currentOpen": opened, "currentActive": 0, "currentInactive": opened,
            "totalStarted": 17 + int(bool(active)), "totalCommitted": 7 + int(committed),
            "totalAborted": 10 + int(aborted), "totalContactedParticipants": 20 + active,
            "totalParticipantsAtCommit": 12 + (active if committed else 0),
            "totalRequestsTargeted": 45 + active + int(done)}
    types = {}
    for name in stats.CATEGORIES:
        chosen = int(name == category)
        types[name] = {"initiated": Long(2 + chosen), "successful": Long(1 + chosen),
                       "successfulDurationMicros": Long(30 + 8 * chosen)}
    return {"ok": 1, "transactions": {**{k: Long(n) for k, n in data.items()}, "commitTypes": types}}


class ShardStatisticsTests(unittest.TestCase):
    def test_profiles_and_participants(self):
        plans = contract.compile_plans(stats.SUITE)
        self.assertEqual(len(plans), 11)
        self.assertEqual(list(run.deployments(plans)), [(replica.SHARDS, plans)])
        for p in plans[1:]:
            self.assertEqual(run.selected(stats.SUITE, p.name), [owners.bootstrap(), p])
            members = [s for s in p.steps if stats.VOTES in s.rules]
            self.assertEqual(len(members), 4)
            self.assertEqual(sum(s.on_member for s in members), 2)
            self.assertEqual(sum(type(s) is owners.DataStep for s in members), 2)
            with self.assertRaisesRegex(ValueError, "router transaction"):
                contract.validate([replace(p, steps=p.steps[:-2])], contract.rulebook())

    def test_router_activation_and_terminal_class(self):
        for category, statements in stats.CASES.items():
            env = {}
            check(stats.router().expect, router(), env)
            for i in range(1, len(statements) + 1):
                check(stats.router(i).expect, router(i), env)
                wrong = router(i)
                wrong["transactions"]["currentActive"] = Long(1)
                with self.assertRaises(Violation):
                    check(stats.router(i).expect, wrong, env)
            terminal = stats.router(len(statements), category)
            reply = router(len(statements), category)
            check(terminal.expect, reply, env)
            for counter in ("totalStarted", "totalCommitted", "totalAborted", "totalParticipantsAtCommit",
                            "totalContactedParticipants", "currentInactive", "currentOpen"):
                bad = deepcopy(reply)
                bad["transactions"][counter] = Long(bad["transactions"][counter] + 1)
                with self.assertRaises(Violation):
                    check(terminal.expect, bad, env)
            for name in stats.CATEGORIES:
                for key, value in (("successful", Long(0)), ("initiated", Long(0)),
                                   ("successfulDurationMicros", Long(23)), ("successfulDurationMicros", 30)):
                    bad = deepcopy(reply)
                    bad["transactions"]["commitTypes"][name][key] = value
                    with self.assertRaises(Violation):
                        check(terminal.expect, bad, env)

    def test_only_two_writers_prepare_and_commit_on_each_member(self):
        def observation(initial, delta):
            return {"ok": 1, "transactions": {"currentPrepared": Long(0),
                                               "totalPrepared": Long(initial + delta),
                                               "totalPreparedThenAborted": Long(2),
                                               "totalPreparedThenCommitted": Long(initial - 2 + delta)}}
        env = {}
        for name, count in ((routing.SHARD, 8), (owners.SHARD, 21)):
            check(stats.member(name).expect, observation(count, 0), env)
        for category in stats.CASES:
            for name, count in ((routing.SHARD, 8), (owners.SHARD, 21)):
                delta = int(category == "twoPhaseCommit")
                terminal = stats.member(name, category).expect
                check(terminal, observation(count, delta), env)
                with self.assertRaises(Violation):
                    check(terminal, observation(count, 1 - delta), env)
                for key in ("currentPrepared", "totalPreparedThenAborted", "totalPreparedThenCommitted"):
                    bad = observation(count, delta)
                    bad["transactions"][key] = Long(1)
                    with self.assertRaises(Violation):
                        check(terminal, bad, env)

    def test_no_unknown_owners_or_ambiguous_classes(self):
        for fn, args in ((stats.router, (0, "abort")), (stats.router, (1, "twoPhaseCommit")),
                         (stats.router, (2, "singleShard")), (stats.router, (3,)),
                         (stats.member, ("unknown",)), (stats.sample, (owners.SHARD, "unsupported"))):
            with self.assertRaises(Unsupported):
                fn(*args)
