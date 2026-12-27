from dataclasses import replace
import unittest

import contract
from mongo80 import dedicated_writes as model, owners
from mongo80.terms import Long, Unsupported, Violation, check


class FirstWriteTests(unittest.TestCase):
    def test_forward_and_inverse_addresses_identify_both_sets_once(self):
        env = {"member": "localhost:21100", "dataMember": "localhost:21101",
               "configConnection": "specRS/localhost:21100", "dataConnection": "dataRS/localhost:21101"}
        reply = {"ok": 1, "map": {"east": env["dataConnection"], "config": env["configConnection"]},
                 "hosts": {env["member"]: "config", env["dataMember"]: "east"},
                 "connStrings": {env["dataConnection"]: "east", env["configConnection"]: "config"}}
        pattern = model.mapping().expect
        check(pattern, reply, dict(env))
        for key in ("map", "hosts", "connStrings"):
            a, b = reply[key].items()
            for bad in (dict([a]), {a[0]: b[1], b[0]: a[1]}, {**reply[key], "external": "unexpected"}):
                with self.assertRaises(Violation):
                    check(pattern, {**reply, key: bad}, dict(env))
        with self.assertRaisesRegex(Violation, "repeated member address"):
            check(pattern, reply, {**env, "member": env["dataMember"]})

    def test_no_assignment_on_read_and_local_absence_after_restoration(self):
        for cmd in model.FIRST:
            plan = model.first_write(cmd)
            prior = [i for i, s in enumerate(plan.steps) if "dedicated.unassigned" in s.rules]
            self.assertEqual(prior, [3, 5])
            self.assertEqual(plan.steps[4].command, "find")
            self.assertEqual(plan.steps[6].command, cmd)
            self.assertNotIn("enableSharding", [s.command for s in plan.steps])
            db = plan.steps[6].request["$db"]
            cursor = {"ns": "config.databases", "id": Long(0), "firstBatch": [{"_id": db, "primary": "east"}]}
            with self.assertRaises(Violation):
                check(plan.steps[5].expect, {"ok": 1, "cursor": cursor}, {})
            check(plan.steps[7].expect, {"ok": 1, "cursor": cursor}, {})
            data, local = plan.steps[-2:]
            self.assertIs(type(data), owners.DataStep)
            self.assertTrue(local.on_member)
            rows = data.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(rows, [{"_id": 1, "v": 7}])
            self.assertEqual(local.expect.fields["cursor"].fields["firstBatch"], [])
            bad = replace(plan, steps=(*plan.steps[:5], *plan.steps[6:]))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())

    def test_router_creates_before_dispatch_and_compares_both_creation_flags(self):
        env = {"dataMember": "localhost:21004"}
        for initial in (True, False):
            plan = model.first_write("createIndexes" if initial else "existing")
            build, = [s for s in plan.steps if s.command == "createIndexes"]
            self.assertEqual(bool(build.review), initial)
            result = {"ok": 1, "createdCollectionAutomatically": False, "numIndexesAfter": 2}
            address = "dataRS/" + env["dataMember"]
            check(build.expect, {**result, "raw": {address: result}}, dict(env))
            flagged = {**result, "createdCollectionAutomatically": True}
            if initial:
                check(build.review.expect, {**flagged, "raw": {address: flagged}}, {})
                for top, inner in ((result, flagged), (flagged, result), (result, result)):
                    with self.assertRaises(Violation):
                        check(build.review.expect, {**top, "raw": {address: inner}}, {})
                for raw in ({}, {address: flagged, "other": flagged}):
                    with self.assertRaises(Violation):
                        check(build.review.expect, {**flagged, "raw": raw}, {})
            with self.assertRaises(Violation):
                check(build.expect, {**flagged, "raw": {address: result}}, dict(env))
            for raw in ({}, {"dataRS/localhost:21005": result}, {address: {**result, "ok": 0}},
                        {address: flagged},
                        {address: {**result, "numIndexesAfter": 3}}):
                with self.assertRaises(Violation):
                    check(build.expect, {**result, "raw": raw}, dict(env))

    def test_index_creation_is_observable_before_insert(self):
        steps = model.first_write("createIndexes").steps
        self.assertEqual([s.command for s in steps[6:10]], ["createIndexes", "find", "listIndexes", "insert"])
        expected = steps[8].expect.fields["cursor"].fields["firstBatch"]
        primary = {"name": "_id_", "key": {"_id": 1}}
        secondary = {"name": "v_1", "key": {"v": 1}}
        check(expected, [secondary, primary], {})
        for bad in ([primary], [primary, primary], [primary, {**secondary, "key": {"v": -1}}]):
            with self.assertRaises(Violation):
                check(expected, bad, {})
        with self.assertRaises(Unsupported):
            model.first_write("find")
        with self.assertRaises(Unsupported):
            model.first_write("update", reopen=True)
