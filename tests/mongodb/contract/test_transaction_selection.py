from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import distinct_priming, routed_txn, transaction_selection as sample
from mongo80.terms import Bind, Ref, Violation, check


class RouterSelection(unittest.TestCase):
    def test_selection_from_same_session_after_commit(self):
        plans = contract.compile_plans(sample.SUITE)
        self.assertEqual(plans, [routed_txn.bootstrap(), *sample.histories()])
        self.assertEqual(contract.compile_plans("distinct-priming"), [routed_txn.bootstrap(), *distinct_priming.histories()])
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

    def test_each_router_precedes_transaction_on_separate_client(self):
        plans = distinct_priming.histories()
        self.assertEqual(len(plans), 4)
        for plan in plans:
            first, second, read = [s for s in plan.steps if s.command == "distinct"]
            offset = plan.steps.index(first)
            self.assertEqual(plan.steps.index(second), offset + 1)
            self.assertTrue(all(s.request.get("clientSlot") == 1 for s in plan.steps[:offset + 3]))
            self.assertEqual(plan.steps[offset + 2].request["api"], "mongoc_server_descriptions_destroy_all")
            self.assertTrue(all("clientSlot" not in s.request for s in plan.steps[offset + 3:]))
            self.assertEqual(plan.steps[offset + 3].request["api"], "mongoc_client_start_session")
            initial = first.request["primeRouter"]
            self.assertEqual(initial, int(plan.name.endswith("reverse")))
            self.assertEqual(second.request["primeRouter"], 1 - initial)
            a, b = [s.expect.fields["events"][0] for s in (first, second)]
            self.assertEqual([a["host"], b["host"]], [sample.ROUTERS[initial], sample.ROUTERS[1 - initial]])
            bindings = {}
            check(a["server"], 21, bindings)
            with self.assertRaises(Violation):
                check(b["server"], 21, bindings)
            check(b["server"], 34, bindings)
            for event in (a, b):
                self.assertTrue({"txnNumber", "startTransaction", "autocommit"} <= set(event["command"].absent))
            transaction = read.expect.fields["events"][0]["command"].fields
            self.assertTrue(transaction["startTransaction"])
            self.assertIs(transaction["autocommit"], False)
            self.assertEqual(transaction["query"], {"x": {"$gte": 8}} if initial else {})
            altered = replace(second, request={**second.request, "primeRouter": initial})
            for replacement in ((), (altered,), (replace(second, request={**second.request, "clientSlot": 2}),)):
                steps = (*plan.steps[:offset + 1], *replacement, *plan.steps[offset + 2:])
                with self.assertRaisesRegex(ValueError, "unregistered distinct priming"):
                    driver.connection_string((27027, 27028), replace(plan, steps=steps), None)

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
