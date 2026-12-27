from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owner_indexes as model, owners, replica
from mongo80.terms import Violation, check


HOSTS = {"member": "localhost:12001", "dataMember": "localhost:12002"}
A, B = "cfg/" + HOSTS["member"], "data/" + HOSTS["dataMember"]


def ok(before, after):
    return {"ok": 1, "numIndexesBefore": before, "numIndexesAfter": after, "createdCollectionAutomatically": False}


class OwnerIndexBuildTests(unittest.TestCase):
    def test_every_build_has_one_result_by_bound_member(self):
        expected = model.reports({"config": 1, "east": 2}, {"config": 3, "east": 3})
        first, second = ok(1, 3), ok(2, 3)
        check(expected, {"ok": 1, "raw": {B: second, A: first}}, HOSTS)
        check(expected, {"ok": 1, "raw": {A: {"ok": 1}, B: {"ok": 1}}}, HOSTS)
        invalid = [{}, {A: first}, {B: second}, {A: second, B: first}, {A: first, B: {"ok": 0}},
                   {A: first, B: ok(2, 2)}, {A: first, B: {**second, "createdCollectionAutomatically": True}},
                   {A: first, B: second, "extra/localhost:3": second},
                   {A: first, "copy/" + HOSTS["member"]: second},
                   {A: first, "cfg/" + HOSTS["dataMember"]: second},
                   {A: first, "/" + HOSTS["dataMember"]: second},
                   {A: first, HOSTS["dataMember"]: second}]
        for raw in invalid:
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "raw": raw}, HOSTS)
        with self.assertRaises(Violation):
            check(expected, {"ok": 1, "raw": {A: first, B: second}}, {**HOSTS, "dataMember": HOSTS["member"]})

    def test_repair_requires_the_missing_shard_and_rechecks_both_owners(self):
        for case, missing, present in (("repair_config", A, B), ("repair_east", B, A)):
            plan = model.program(case)
            seed, = (s for s in plan.steps if "diagnostic.seed" in s.rules)
            self.assertEqual(type(seed) is owners.DataStep, missing == A)
            builds = [s for s in plan.steps if model.BUILD in s.rules]
            self.assertEqual(len(builds), 2)
            self.assertEqual(builds[0].request, builds[1].request)
            correct = {missing: ok(1, 2), present: ok(2, 2)}
            check(builds[0].expect, {"ok": 1, "raw": correct}, HOSTS)
            check(builds[0].expect, {"ok": 1, "raw": {missing: ok(1, 2)}}, HOSTS)
            for raw in ({present: ok(2, 2)}, {**correct, present: ok(1, 2)}):
                with self.assertRaises(Violation):
                    check(builds[0].expect, {"ok": 1, "raw": raw}, HOSTS)
            with self.assertRaises(Violation):
                check(builds[1].expect, {"ok": 1, "raw": correct}, HOSTS)
            check(builds[1].expect, {"ok": 1, "raw": {A: ok(2, 2), B: ok(2, 2)}}, HOSTS)
            for i, step in enumerate(plan.steps):
                if model.LIST in step.rules:
                    self.assertTrue(plan.steps[i-2].on_member)
                    self.assertIs(type(plan.steps[i-1]), owners.DataStep)
                    self.assertEqual(plan.steps[i+1].request["checkIndexes"], True)
                    self.assertEqual(plan.steps[i+1].expect.fields["cursor"].fields["firstBatch"], [])

    def test_three_listings_and_data_are_required_through_restart(self):
        plans = list(contract.compile_plans(model.SUITE))
        self.assertEqual(len(plans), 8)
        self.assertEqual(list(run.deployments(plans)), [(replica.SHARDS, [plans[0], p]) for p in plans[1:]])
        plan = model.recovery()
        reopen, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        self.assertEqual(plan.steps[reopen].preserve, ("partitionId",))
        self.assertEqual([len([s for s in group if model.LIST in s.rules])
                          for group in (plan.steps[:reopen], plan.steps[reopen:])], [1, 2])
        removed = replace(plan, steps=tuple(s for s in plan.steps if model.LIST not in s.rules))
        with self.assertRaisesRegex(ValueError, "two-shard"):
            contract.validate([removed], contract.rulebook())

    def test_c_model_uses_one_operation_and_the_real_database(self):
        program = model.client()
        build, listing = [s for s in program.steps if model.CALL in s.rules]
        self.assertEqual((build.command, listing.command), ("createIndexes", "listIndexes"))
        for step in (build, listing):
            event, = step.expect.fields["events"]
            self.assertEqual(event["database"], "route_owner_indexes_client")
            self.assertEqual(step.request["database"], event["database"])
        self.assertEqual(len(build.request["models"]), 2)
        self.assertEqual(len(listing.expect.fields["rows"].members), 3)
        with self.assertRaises(Violation):
            check(build.expect.fields["reply"], {"ok": 1, "raw": {A: ok(1, 3)}}, HOSTS)
