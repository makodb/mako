import unittest

from mongo80 import migration_fields as migration, routing
from mongo80.terms import Unsupported


class MigrationFields(unittest.TestCase):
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
        sequence = [s.command for s in steps if s.command in ("removeShard", "movePrimary")]
        self.assertEqual(sequence, ["removeShard", "removeShard", "movePrimary", "removeShard"])
