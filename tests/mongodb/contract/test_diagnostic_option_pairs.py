"""Diagnostic contrasts, unchanged identities and scoped inventories."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
import run
from mongo80 import diagnostic_option_pairs as cases, stable_client
from mongo80.terms import Bind, Kind, Number, Ref, same_pattern


class DiagnosticOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {p.name.removeprefix("diagnostic_type_"): p for p in cases.histories(driver=False)}
        plans = stable_client.ordinary(cases.histories(driver=True))
        cls.client = {p.name.removeprefix("driver-diagnostic_type_"): p for p in plans}

    def test_manual_paths_and_contrasts(self):
        plans = list(self.raw.values())
        _, manual = ledger.options(plans)
        index = option_evidence.planned({name: manual[name] for name in cases.SCOPE}, plans)
        self.assertEqual(index["totals"]["accepted"]["planned"], 27)
        self.assertEqual(index["totals"]["typePair"]["planned"], 25)
        for row in index["options"]:
            self.assertEqual("typePair" in row, row["path"] != "comment")
            self.assertEqual("valuePair" in row, row["path"] in ("sampleRate", "verbosity"))
        self.assertEqual(self.raw.keys(), self.client.keys())
        for name, plan in self.raw.items():
            client = self.client[name]
            self.assertEqual([s.command for s in plan.steps], [s.command for s in client.steps])
            pos, = (i for i, s in enumerate(plan.steps) if s.invalid_type)
            self.assertFalse(client.steps[pos].expect.fields["success"])
            self.assertTrue(cases.independent(plan, pos + 1))

    def test_different_measurements_use_the_same_half_open_range(self):
        for key in ("min", "max", "keyPattern", "estimate"):
            plan = self.raw["dataSize_" + key]
            valid = plan.steps[2]
            self.assertEqual((valid.request["min"], valid.request["max"]), ({"_id": 1}, {"_id": 3}))
            self.assertEqual(valid.expect.fields["numObjects"], Number(2, True))
            self.assertEqual(valid.expect.fields["size"], Number(256 if key == "estimate" else 192, True))
            self.assertEqual(plan.steps[-1].command, "find")

    def test_uuid_and_digest_bound_before_rejection(self):
        for field in ("collections", "maxTimeMS"):
            plan = self.raw["dbHash_" + field]
            initial, bad, selected, last = plan.steps[-4:]
            self.assertEqual(bad.invalid_type, field)
            for step in (selected, last):
                self.assertEqual(step.expect.fields["uuids"], initial.expect.fields["uuids"])
                self.assertEqual(step.expect.fields["md5"], Ref(initial.expect.fields["md5"].name))
                self.assertEqual(list(step.expect.fields["collections"]), ["base"])
                self.assertIs(type(initial.expect.fields["collections"]["base"]), Bind)
                self.assertEqual(step.expect.fields["collections"]["base"],
                                 Ref(initial.expect.fields["collections"]["base"].name))
            self.assertFalse(run.independent_tail(plan, 5))
            self.assertTrue(run.independent_tail(plan, 6))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 6))

    def test_binary_interpretations_leave_every_primary_rejection_intact(self):
        cases = {"dbHash_collections": "hash_binary_scope"}
        cases.update({"validate_" + path: "validate_binary_flag" for path in
                      ("checkBSONConformance", "full", "metadata", "repair")})
        for name, plan in self.raw.items():
            pos, = (i for i, s in enumerate(plan.steps) if s.invalid_type)
            wire, call = plan.steps[pos], self.client[name].steps[pos]
            self.assertEqual(wire.expect.fields["ok"], Number(0))
            if name not in cases:
                self.assertIsNone(wire.review)
                continue
            self.assertEqual(wire.review.rule, "option." + cases[name])
            self.assertEqual(call.review.rule, "client." + cases[name])
            self.assertIs(call.review.expect.fields["success"], True)
            self.assertTrue(same_pattern(call.review.expect.fields["events"], call.expect.fields["events"]))
            fields = wire.review.expect.fields
            self.assertEqual(fields["ok"], Number(1))
            if name == "dbHash_collections":
                self.assertEqual(fields["collections"], {"base": Kind.CHECKSUM, "other": Kind.CHECKSUM})
                self.assertEqual(fields["uuids"], {"base": Kind.UUID, "other": Kind.UUID})
            elif name == "validate_metadata":
                self.assertIs(fields["valid"], True)
                self.assertNotIn("nrecords", fields)
            else:
                self.assertEqual(fields["uuid"], Kind.UUID)
                self.assertEqual("indexDetails" in fields, name == "validate_full")

    def test_metadata_scopes_have_different_competing_namespaces(self):
        for key in cases.SCOPE["validateDBMetadata"]:
            steps = self.raw["validateDBMetadata_" + key].steps[-4:]
            groups = [{r.fields["ns"] for r in s.expect.fields["apiVersionErrors"].members} for s in steps]
            self.assertEqual(list(map(len, groups)), [1, 2, 2, 0])
            self.assertEqual(groups[0], groups[1] & groups[2])
            self.assertTrue(all(n.endswith(".base") for n in groups[2]))

    def test_collection_identity_and_index_preservation(self):
        for key in cases.SCOPE["validate"]:
            plan = self.raw["validate_" + key]
            initial, bad, good, later = plan.steps[2:6]
            self.assertEqual(bad.invalid_type, key)
            self.assertIs(good.request[key], key != "background")
            first, second = (s.expect.fields["cursor"].fields["firstBatch"][0].fields["info"].fields["uuid"]
                             for s in (initial, later))
            self.assertIs(type(first), Bind)
            self.assertEqual(second, Ref(first.name, first.kind))
            self.assertEqual([s.command for s in plan.steps[-2:]], ["find", "listIndexes"])
        for key in cases.SCOPE["compact"]:
            plan = self.raw["compact_" + key]
            before, after = plan.steps[4:6], plan.steps[-2:]
            self.assertTrue(same_pattern(before[1], after[1]))
            self.assertEqual(before[0].request, after[0].request)
            a, b = [s.expect.fields["cursor"].fields["firstBatch"] for s in (before[0], after[0])]
            self.assertNotEqual(a.label, b.label)
            self.assertTrue(same_pattern(a, replace(b, label=a.label)))
            self.assertIn("estimatedBytesFreed", plan.steps[6].expect.fields)
            self.assertIn("bytesFreed", plan.steps[6].expect.absent)

    def test_profile_controls_do_not_erase_the_public_note_check(self):
        raw = self.raw["profile_filter"]
        client = self.client["profile_filter"]
        self.assertEqual(raw.steps[3].review.rule, "profile.note")
        self.assertEqual(client.steps[3].review.rule, "client.profiling")
        self.assertIn("client.profile_result", client.steps[3].rules)
        for key in cases.SCOPE["profile"]:
            plan = self.raw["profile_" + key]
            before, after = plan.steps[0], plan.steps[-1]
            self.assertTrue(same_pattern(before.expect, after.expect))
            local, other = plan.steps[-4:-2]
            self.assertEqual(local.expect.fields["was"], Number(1, True))
            self.assertEqual(other.expect.fields["was"], Number(0, True))
            for shared in ("sampleRate", "slowms"):
                self.assertEqual(local.expect.fields[shared], other.expect.fields[shared])
