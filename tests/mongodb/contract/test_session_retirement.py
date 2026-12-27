from copy import deepcopy
from dataclasses import replace
import unittest
from uuid import uuid4

import contract
import driver
import session_retirement
from mongo80 import session_retire as retire, session_sweep as sweep
from mongo80.terms import Binary, Violation, check


def observation():
    ids = [{"id": Binary(uuid4().bytes, 4)} for _ in range(2)]
    pings = [{"name": "ping", "database": "admin", "command": {"ping": 1, "lsid": doc}} for doc in ids]
    cleanup = {"name": "endSessions", "database": "admin", "command": {"endSessions": ids[::-1]}}
    return [{"success": True, "ids": ids, "events": pings},
            {"success": True, "events": [cleanup], "serverReplies": [{"name": "endSessions", "reply": {"ok": 1}}]}]


class SessionRetirement(unittest.TestCase):
    def check_cleanup(self, observations):
        session_retirement.summarize(observations)
        for step, item in zip(retire.history(2).steps, observations, strict=True):
            check(step.expect, item, {})

    def test_all_identities_and_callbacks_survive_projection(self):
        original = observation()
        self.check_cleanup(deepcopy(original))
        for change in ("repeated", "extra", "missing", "swapped", "foreign", "no_reply", "lsid", "bad_reply"):
            pending = deepcopy(original)
            start, close = pending
            command = close["events"][0]["command"]
            returned = command["endSessions"]
            if change == "repeated":
                returned[1] = returned[0]
            elif change == "extra":
                returned.append(returned[0])
            elif change == "missing":
                returned.pop()
            elif change == "swapped":
                start["events"].reverse()
            elif change == "foreign":
                returned[0] = observation()[0]["ids"][0]
            elif change == "no_reply":
                close["serverReplies"].clear()
            elif change == "lsid":
                command["lsid"] = returned[0]
            elif change == "bad_reply":
                close["serverReplies"][0]["reply"] = {"ok": 0}
            with self.subTest(change=change), self.assertRaises(Violation):
                self.check_cleanup(pending)

    def test_only_registered_pools_use_the_compound_operation(self):
        plans = retire.histories()
        self.assertEqual([p.steps[1].expect.fields["batchCounts"] for p in plans],
                         [[2], [10000], [10000, 1]])
        rules = contract.rulebook()
        contract.validate(plans, {key: rules[key] for key in (retire.USED, retire.CLOSE)}, "client")
        for plan in plans:
            self.assertTrue(retire.registered(plan))
            self.assertIn("127.0.0.1", driver.connection_string(27017, plan, None))
            self.assertEqual(len(list(driver.inputs(plan))), 2)
        for count in (True, 2.0, -1, 10002):
            bad = deepcopy(plans[0])
            bad.steps[0].request["retireSessions"] = count
            self.assertFalse(retire.registered(bad))
            with self.assertRaises(ValueError):
                driver.connection_string(27017, bad, None)
            with self.assertRaises(ValueError):
                list(driver.inputs(bad))
        self.assertFalse(retire.registered(replace(plans[0], profile="standalone")))

    def test_private_pool_reuse_and_cleanup_error(self):
        self.assertEqual(len(sweep.CASES), 5)
        for case in sweep.CASES:
            plan, replies = case.compile()
            self.assertEqual(case.minutes, case.hello()["logicalSessionTimeoutMinutes"])
            self.assertEqual(len(plan.steps), 7)
            fresh = case.minutes == 1
            self.assertEqual(len(replies), 2 if fresh else 3)
            self.assertEqual(bool(plan.steps[-1].expect.fields["events"]), not fresh)
            self.assertEqual(bool(replies[-1]["ok"]), not case.reject)
            for same in (False, True):
                ids = observation()[0]["ids"]
                if same:
                    ids[1] = ids[0]
                env = {}
                for i, index in enumerate((1, 4)):
                    cmd = plan.steps[index].expect.fields["events"][0]["command"]
                    actual = {"ping": 1, "lsid": ids[i]}
                    if i == 1 and same == fresh:
                        with self.assertRaises(Violation):
                            check(cmd, actual, env)
                    else:
                        check(cmd, actual, env)
        with self.assertRaises(ValueError):
            sweep.Case(1, True)
