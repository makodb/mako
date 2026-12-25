from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import routed_txn, transaction_selection as sample
from mongo80.terms import Bind, Ref, Violation, check


class RouterSelection(unittest.TestCase):
    def test_selection_from_same_session_after_commit(self):
        plans = contract.compile_plans(sample.SUITE)
        self.assertEqual(plans, [routed_txn.bootstrap(), *sample.histories()])
        for plan, transaction in zip(plans[1:], [True, False], strict=True):
            starts = [s.expect.fields["events"][0] for s in plan.steps if s.command == "find"]
            commits = [s.expect.fields["events"][0] for s in plan.steps if s.command == "commitTransaction"]
            self.assertEqual(len(starts), 50)
            self.assertEqual(len(commits), 51 if transaction else 1)
            owner = commits[0]["command"].fields["lsid"]
            for i, event in enumerate(starts, 1):
                cmd = event["command"]
                self.assertEqual(cmd.fields["lsid"], owner)
                self.assertEqual(cmd.fields["readConcern"]["afterClusterTime"].name, f"beforeRead{i}")
                self.assertIsInstance(event["host"], Bind)
                if transaction:
                    self.assertEqual(cmd.fields["txnNumber"], i + 1)
                    self.assertIs(cmd.fields["startTransaction"], True)
                    self.assertIs(cmd.fields["autocommit"], False)
                    for key in ("host", "server"):
                        self.assertIsInstance(commits[i][key], Ref)
                        self.assertEqual(commits[i][key].name, event[key].name)
                else:
                    self.assertTrue({"txnNumber", "autocommit", "startTransaction"}.issubset(cmd.absent))

    def test_host_set_uses_read_events_only(self):
        for plan in sample.histories():
            identity = {"firstMongos": "b", "secondMongos": "a"}
            def extract(hosts):
                inputs = iter(hosts)
                rows = [{"success": True, "events": [{"name": "find", "host": next(inputs)}]
                         if s.command == "find" else [{"name": "commitTransaction", "host": "b"}]
                         if s.command == "commitTransaction" else []} for s in plan.steps]
                return driver.project_observations(plan, plan.steps, rows)[-1]
            last = plan.steps[-1].expect
            result = extract(["a"] * 49 + ["b"])
            check(last, result, identity)
            for wrong in (extract(["a"] * 50), extract(["a"] * 49 + ["c"]),
                          dict(result, reads=49), dict(result, readHosts=["b", "b"])):
                with self.assertRaises(Violation):
                    check(last, wrong, identity)

    def test_two_distinct_mongoses_and_exact_program(self):
        plan = sample.history(True)
        discover, = (s for s in plan.steps if s.request.get("sampleRouters"))
        router = {"host": "a", "type": "Mongos"}
        check(discover.expect, dict(success=True, events=[], count=2, routers=[router, dict(router, host="b")]), {})
        with self.assertRaises(Violation):
            check(discover.expect, dict(success=True, events=[], count=2, routers=[router, router]), {})
        ports = (27027, 27028)
        self.assertIn("localThresholdMS=1000", driver.connection_string(ports, plan, None))
        with self.assertRaisesRegex(ValueError, "unregistered transaction selection"):
            driver.connection_string(ports, replace(plan, steps=plan.steps[:-1]), None)
