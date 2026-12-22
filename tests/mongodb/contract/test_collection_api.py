import unittest
from dataclasses import replace

import contract
from mongo80 import collection_api
from mongo80.terms import Unsupported


class DirectCollectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {p.name.removeprefix("driver-collection_"): p
                     for p in contract.compile_plans("collection-api")}

    def test_public_calls_are_distinct_from_options_variants(self):
        calls = [c.request["api"] for p in self.plans.values() for c in p.steps]
        for name in ("command_with_opts", "drop", "drop_index", "insert", "update", "remove",
                     "rename", "find_and_modify"):
            self.assertIn("mongoc_collection_" + name, calls)
        for method in ("new", "destroy"):
            self.assertEqual(calls.count("mongoc_index_model_" + method), 3)

    def test_flags_affect_both_events_and_state(self):
        calls = self.plans["flags"].steps
        inserts = [c for c in calls if c.command == "insert"]
        self.assertEqual([c.expect.fields["success"] for c in inserts], [True, False, True, True])
        self.assertEqual(inserts[1].expect.fields["error"].fields["code"], 11000)
        for c in calls:
            if c.command != "find":
                self.assertIn("reply", c.expect.absent)
                self.assertNotIn("opts", c.request)
        cmds = [c.expect.fields["events"][0]["command"].fields for c in calls if c.command == "update"]
        flags = [cmd["updates"][0].fields for cmd in cmds]
        self.assertEqual([(f["multi"], f["upsert"]) for f in flags],
                         [(False, False), (False, True), (True, False)])
        deletes = [c.expect.fields["events"][0]["command"].fields["deletes"][0] for c in calls
                   if c.command == "delete"]
        self.assertEqual([cmd.fields["limit"] for cmd in deletes], [1, 0, 0])
        reads = [[row["n"] for row in c.expect.fields["rows"]] for c in calls if c.command == "find"]
        self.assertEqual(reads, [[8, 5, 3], [1, 5, 3], [1, 5, 3, 11], [11, 15, 13, 11],
                                 [11, 15, 13], [11], []])

    def test_before_after_and_missing_images(self):
        calls = self.plans["direct_modify"].steps
        images = [c.expect.fields["reply"].fields["value"] for c in calls if c.command == "findAndModify"]
        self.assertEqual(images, [{"n": 3}, {"_id": 3, "n": 0}, {"_id": 9, "n": 12},
                                  {"_id": 9, "n": 12}, None])
        self.assertEqual([row["n"] for row in calls[-1].expect.fields["rows"]], [8, 4, 0])

    def test_rename_reuses_the_handle_and_empties_source(self):
        for drop in (False, True):
            calls = self.plans[f"direct_rename_{int(drop)}"].steps
            rename, old = calls[-2:]
            first, second = rename.expect.fields["events"]
            self.assertEqual(first["database"], "admin")
            self.assertEqual("dropTarget" in first["command"].absent, not drop)
            self.assertEqual(first["command"].fields.get("dropTarget"), True if drop else None)
            self.assertEqual(second["command"].fields["find"], rename.request["newName"])
            self.assertEqual(rename.expect.fields["rows"], [{"_id": 1, "price": 10}])
            self.assertEqual(old.request["collection"], rename.request["collection"])
            self.assertEqual(old.expect.fields["rows"], [])

    def test_owned_model_copies_input_and_cannot_be_reused_after_release(self):
        owner = collection_api.Owned()
        owner.catalog.exists = True
        model = {"keys": {"x": 1}, "options": {"name": "original"}}
        owner.acquire(0, model)
        model["keys"]["x"] = -1
        model["options"]["name"] = "changed"
        owner.submit([0])
        event, = owner.calls[-1].expect.fields["events"]
        self.assertEqual(event["command"].fields["indexes"], [{"key": {"x": 1}, "name": "original"}])
        for fn, args in ((owner.acquire, (0, model)), (owner.submit, ([0, 0],)), (owner.finish, ())):
            with self.assertRaises(Unsupported):
                fn(*args)
        owner.release(0)
        for fn, args in ((owner.submit, ([0],)), (owner.release, (0,))):
            with self.assertRaises(Unsupported):
                fn(*args)
        owner.acquire(0, model)
        owner.release(0)
        owner.finish()

    def test_model_order_and_command_options(self):
        plan = self.plans["retained_models"]
        count = plan.steps[1]
        cmd, = count.expect.fields["events"]
        self.assertEqual(cmd["command"].fields["comment"], "explicit count")
        self.assertIn("$readPreference", cmd["command"].absent)
        self.assertEqual(count.expect.fields["reply"].fields["n"].value, 1)
        pair, single = [c for c in plan.steps if "modelSlots" in c.request]
        self.assertEqual(pair.request["modelSlots"], [1, 0])
        self.assertEqual(single.request["modelSlots"], [0])
        specs = pair.expect.fields["events"][0]["command"].fields["indexes"]
        self.assertEqual([s["name"] for s in specs], ["y_-1", "ordered_x"])
        for bad in ([0, 1], [1, 1], [2], []):
            changed = replace(pair, request={**pair.request, "modelSlots": bad})
            steps = tuple(changed if c is pair else c for c in plan.steps)
            with self.assertRaisesRegex(ValueError, "index model lifetime"):
                contract.validate([replace(plan, steps=steps)], contract.rulebook(), "client")

    def test_routed_command_ignores_inherited_secondary_preference(self):
        plan = self.plans["routed_count"]
        self.assertEqual(plan.profile, "router")
        count = plan.steps[-1]
        self.assertEqual(count.request["ownerPreference"]["mode"], "secondaryPreferred")
        self.assertIn("$readPreference", count.expect.fields["events"][0]["command"].absent)
        with self.assertRaisesRegex(ValueError, "owner preference"):
            contract.validate([replace(plan, profile="standalone")], contract.rulebook(), "client")
