"""Placement type pairs must retain identity and check routing before mutation."""

from dataclasses import replace
import unittest

import contract
import ledger
from mongo80 import command_aliases, declared_placement as cases, placement, shard_fields
from mongo80.terms import Binary, Number


class PlacementDeclarations(unittest.TestCase):
    def test_the_original_uuid_is_required_in_catalog_checks_and_retries(self):
        for command in (cases.SHARD, cases.keys.REFINE):
            plan = cases.identity(command)
            (i, bad), (j, valid) = [(i, s) for i, s in enumerate(plan.steps) if s.command == command]
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertEqual(bad.request, {**valid.request, cases.UUID: Binary(b"wrong")})
            self.assertEqual(valid.request[cases.UUID], shard_fields.CURRENT)
            for group in (plan.steps[i + 1:j], plan.steps[j + 1:]):
                self.assertTrue({"find", "listIndexes", "listCollections", "aggregate"} <= {s.command for s in group})
                listing, = (s for s in group if s.command == "listCollections")
                row, = listing.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(row.fields["info"].fields["uuid"], shard_fields.CURRENT)

    def test_numeric_four_keeps_the_single_shard_map(self):
        plan = cases.initial()
        bad, valid = [s for s in plan.steps if s.command == cases.SHARD]
        self.assertEqual(bad.request[cases.INITIAL], Binary(b"wrong"))
        self.assertEqual(valid.request[cases.INITIAL], 4)
        chunks, = (s for s in plan.steps if s.request.get("find") == "chunks")
        self.assertEqual(chunks.request["filter"]["uuid"], shard_fields.CURRENT)
        self.assertEqual(chunks.expect.fields["cursor"].fields["firstBatch"], [{"shard": placement.SHARD}])

    def test_literal_alias_and_retained_unsharded_control(self):
        plan = cases.alias()
        bad, valid = [s for s in plan.steps if type(s) is command_aliases.Alias]
        for step in (bad, valid):
            self.assertEqual(step.command, cases.SHARD)
            self.assertEqual(next(iter(step.request)), cases.ALIAS)
        self.assertEqual(bad.request[cases.ALIAS], Binary(b"wrong"))
        self.assertIs(type(valid.request[cases.ALIAS]), str)
        self.assertEqual(bad.invalid_type, cases.SHARD)
        _, commands = ledger.options([plan])
        row, = [r for r in commands[cases.SHARD]["fields"] if r["role"] == "argument"]
        self.assertEqual(row["occurrences"], 1)
        with self.assertRaisesRegex(ValueError, "expected string"):
            altered = tuple(replace(s, invalid_type=None) if s is bad else s for s in plan.steps)
            ledger.options([replace(plan, steps=altered)])
        shortened = tuple(s for s in plan.steps if "placement.unsharded" not in s.rules)
        with self.assertRaisesRegex(ValueError, "invalid command alias"):
            contract.validate([replace(plan, steps=shortened)], {})
