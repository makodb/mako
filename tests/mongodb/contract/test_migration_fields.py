import unittest

from mongo80 import jumbo, migration_fields as migration, owners, routing
from mongo80.terms import Binary, IfPresent, Number, Unsupported, Violation, check, same_pattern


class MigrationFields(unittest.TestCase):
    def test_force_setting_changes_both_ownership_and_physical_expectations(self):
        for chunk in (True, False):
            for marked in (False, True):
                for force in (False, True):
                    plan = migration.oversized(chunk, force, marked)
                    move, catalog, routed, donor, recipient = plan.steps[-5:]
                    self.assertEqual(move.command, "moveChunk" if chunk else "moveRange")
                    self.assertIs(move.request["forceJumbo"], force)
                    self.assertEqual(plan.steps.count(jumbo.observe(True, wait=True)), int(marked))
                    self.assertEqual(move.expect.fields["ok"].value, int(force))
                    self.assertTrue(donor.on_member)
                    self.assertIsInstance(recipient, owners.DataStep)
                    interval, = catalog.expect.fields["cursor"].fields["firstBatch"]
                    self.assertEqual(interval["shard"], owners.SHARD if force else routing.SHARD)
                    sizes = [len(s.expect.fields["cursor"].fields["firstBatch"]) for s in (routed, donor, recipient)]
                    self.assertEqual(sizes, [16, 0, 16] if force else [16, 16, 0])
        with self.assertRaises(Unsupported):
            migration.oversized(False, 1, False)

    def test_range_throttle_single_voter(self):
        for throttle, w in ((True, 2), (True, 1), (False, 1)):
            plan = migration.throttled(throttle, w)
            move, = (s for s in plan.steps if s.command == "moveRange")
            self.assertIs(move.request["secondaryThrottle"], throttle)
            self.assertEqual(move.expect.fields["ok"].value, int(w == 1))
            self.assertEqual("writeConcern" in move.request, throttle)
            self.assertIsInstance(plan.steps[-2], owners.DataStep)
            if w == 1:
                self.assertTrue(plan.steps[-2].expect.fields["cursor"].fields["firstBatch"])
            else:
                self.assertEqual(move.expect.fields["code"].value, 100)
        with self.assertRaises(Unsupported):
            migration.throttled(True, True)

    def test_acknowledgment_and_actual_ownership_are_separate_checks(self):
        def response(cur):
            return {"ok": 1, "cursor": cur.fields}

        for aligned in (True, False):
            plan = migration.throttled(True, 2, aligned=aligned)
            catalog, donor, recipient = [s for s in plan.steps if migration.EFFECT in s.rules]
            self.assertTrue(donor.on_member)
            self.assertIsInstance(recipient, owners.DataStep)
            initial = catalog.review.expect.fields["cursor"]
            self.assertEqual(len(initial.fields["firstBatch"]), 3)
            moved = catalog.expect.choices[1].fields["cursor"]
            self.assertEqual(len(moved.fields["firstBatch"]), 3 if aligned else 5)
            for i, cur in enumerate((initial, moved)):
                env = {}
                check(catalog.expect, response(cur), env)
                for step in donor, recipient:
                    options = [choice.fields["cursor"] for choice in step.expect.choices]
                    with self.assertRaisesRegex(Violation, "inconsistent outcomes"):
                        check(step.expect, response(options[1-i]), env)
                    check(step.expect, response(options[i]), env)
            rows = moved.fields["firstBatch"]
            for change in ({"shard": "unknown"}, {"min": {"_id": 6}}):
                bad = [rows[0], {**rows[1], **change}, *rows[2:]]
                with self.assertRaises(Violation):
                    check(catalog.expect, {"ok": 1, "cursor": {**moved.fields, "firstBatch": bad}}, {})

    def test_blocking_request_must_inspect_both_physical_copies(self):
        for chunk in False, True:
            for wait in False, True:
                plan = migration.transfer(chunk, wait)
                name = "moveChunk" if chunk else "moveRange"
                command, = [s.request for s in plan.steps if s.command == name]
                self.assertIs(command["waitForDelete"], wait)
                self.assertNotIn("_waitForDelete", command)
                rules = [s.rules[-1] for s in plan.steps]
                self.assertEqual(rules.count("manual.retained"), 0 if wait else 2)
                self.assertEqual(rules.count("manual.window"), 1 if wait else 3)
                if wait:
                    self.assertEqual(rules[-2:], ["partition.resident"] * 2)
            with self.assertRaises(Unsupported):
                migration.transfer(chunk, 1)

    def test_explicit_destination_preserves_primary_until_an_explicit_move(self):
        steps = migration.destination().steps
        start, = [s for s in steps if "manual.destination" in s.rules]
        self.assertEqual(start.request["destinationShard"], routing.SHARD)
        additions = set()
        for path in ("destinationShard", "to"):
            i, = [i for i, s in enumerate(steps) if s.request.get(path) == Binary(b"wrong")]
            self.assertEqual(steps[i].expect.fields["ok"], Number(0))
            j = i + (3 if path == "destinationShard" else 2)
            start = i - (j - i)
            self.assertIn("migration.shard_name", steps[start].rules)
            self.assertEqual(steps[start].request, {**steps[j].request, path: ""})
            self.assertEqual(steps[start].expect.fields["ok"], Number(0))
            self.assertTrue(same_pattern(steps[start + 1:i], steps[i + 1:j]))
            additions.update(range(start, i))
            self.assertEqual(steps[i].request, {**steps[j].request, path: Binary(b"wrong")})
            primary = owners.primary_row("route_only_primary", owners.SHARD)
            self.assertTrue(same_pattern(steps[j - 1], primary))
            if path == "destinationShard":
                self.assertEqual(steps[i + 1].command, "listShards")
                for member in steps[i + 1].expect.fields["shards"].members:
                    self.assertTrue(same_pattern(member.fields["draining"], IfPresent(False)))
            additions.update(range(i, j))
        sequence = [s.command for i, s in enumerate(steps) if i not in additions
                    and s.command in ("removeShard", "movePrimary")]
        self.assertEqual(sequence, ["removeShard", "removeShard", "movePrimary", "removeShard"])
