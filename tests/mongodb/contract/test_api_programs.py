from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import api_programs, stable_client
from mongo80.terms import Long, Unsupported, Violation, check


def measured(plan):
    step, = (s for s in plan.steps if "client.api_program" in s.rules)
    return step


class ApiPrograms(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans("api-programs")
        cls.catalog = sources.rows("stable")
        cls.crud = cls.plans[:-2]
        cls.transactions = cls.plans[-2:]

    def test_all_ordinary_versioned_cases(self):
        rows = [r for r in sources.rows("unified") if r["suite"].startswith("versioned_api/")]
        self.assertEqual(len(rows), 41)
        self.assertEqual(len(self.plans), 37)
        self.assertEqual({r["history"] for r in rows if r["gate"] == "candidate"}, {p.name for p in self.plans})
        peers = contract.driver_cases(contract.rulebook())["cases"]
        self.assertTrue(all(r["history"] in peers for r in rows if r["gate"] == "conditional"))
        self.assertEqual(sum(len(measured(p).expect.fields["events"]) for p in self.crud), 47)

    def test_api_on_all_events_and_missing_flags_forbidden(self):
        for plan in self.plans:
            configure = plan.steps[0]
            self.assertEqual(configure.request["api"], "mongoc_client_set_server_api")
            params = stable_client.api_fields(configure.request["serverApi"])
            for call in plan.steps[1:]:
                for event in call.expect.fields["events"]:
                    cmd = event["command"]
                    self.assertTrue(set(params.absent) <= set(cmd.absent))
                    self.assertEqual({k: cmd.fields[k] for k in params.fields}, params.fields)
                    with self.assertRaises(Violation):
                        check(params, {**params.fields, params.absent[0]: False}, {})

    def test_bulk_groups_and_continuation(self):
        groups = [[e["name"] for e in measured(p).expect.fields["events"]] for p in self.crud]
        self.assertEqual(groups.count(["find", "getMore"]), 2)
        self.assertEqual(groups.count(["insert", "update", "delete", "update", "delete", "update"]), 2)
        self.assertEqual(groups.count(["bulkWrite"]), 1)
        plan = next(p for p in self.crud if len(measured(p).expect.fields["events"]) == 6)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], [{"_id": 4, "x": 44}])
        incomplete = replace(plan, steps=plan.steps[:-2] + plan.steps[-1:])
        with self.assertRaisesRegex(ValueError, "versioned program"):
            contract.validate([incomplete], contract.rulebook(), "client")

    def test_strict_rejections_are_not_empty_success(self):
        failed = [measured(p) for p in self.crud if measured(p).expect.fields.get("success") is False]
        self.assertCountEqual([s.command for s in failed], ["aggregate", "distinct"])
        for s in failed:
            result = s.expect.fields
            error = result.get("errorReply", result.get("reply"))
            self.assertEqual(error.fields["codeName"], "APIStrictError")
            self.assertEqual(result["error"].fields["code"], 323)
            if s.command == "aggregate":
                self.assertEqual(result["rows"], [])
            else:
                with self.assertRaises(Violation):
                    check(result["error"].fields["message"], "unknown failure", {})

    def test_no_oracle_values_in_vectors(self):
        v = sources.rows("api_programs")[0]
        for change in ({"events": [{}]}, {"expectResult": {}}, {"owner": "database"}, {"strict": 1}):
            with self.assertRaises(Unsupported):
                api_programs.published({**v, **change}, self.catalog)
        txn = sources.rows("api_transactions")[0]
        with self.assertRaises(Unsupported):
            api_programs.transaction({**txn, "outcome": []})

    def test_transactions_bind_session_number_and_postcondition(self):
        for plan in self.transactions:
            self.assertEqual(plan.profile, "replica")
            steps = [s for s in plan.steps if "client.api_transaction" in s.rules]
            first, second, finish = [s.expect.fields["events"][0]["command"] for s in steps]
            self.assertIs(first.fields["startTransaction"], True)
            for cmd in (second, finish):
                self.assertIn("startTransaction", cmd.absent)
                self.assertEqual(cmd.fields["lsid"], first.fields["lsid"])
                self.assertEqual(cmd.fields["txnNumber"], Long(1))
            self.assertIn("writeConcern", first.absent)
            self.assertIn("writeConcern", second.absent)
            count = 7 if steps[-1].command == "commitTransaction" else 5
            self.assertEqual([r["_id"] for r in plan.steps[-1].expect.fields["rows"]], list(range(1, count + 1)))
            self.assertNotIn("useSession", plan.steps[-1].request)
