from dataclasses import replace
import hashlib
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import contract
import contract_export as export
import driver_model
import run
from mongo80 import client_modify
from mongo80.terms import Contains, FreshPassword, Long, Number


class ExportTests(unittest.TestCase):
    def test_every_compiled_history_matches_its_reviewable_digest(self):
        rows = export.verify(export.models(), complete=True)
        suites = ("all", "pool-events", "failpoints", "server-faults", "router-faults",
                  "discovery-faults", "pool-faults", "driver-helpers", "primary-catchup", "record-replication",
                  "await-commit", "partition-source", "routed-lag",
                  "member-discovery", "initial-sync", "reshard-recovery", "retry-timeouts", "sync-chaining",
                  "backup-refinement", "required-api", "preset-resharding", "authenticated-retries",
                  "authentication-monitoring",
                  "balanced-endpoints", "balanced-pools", "balanced-logging", "key-vault", "oidc-protocol", "queryable")
        self.assertEqual(len(rows), sum(len(contract.compile_plans(s)) for s in suites) +
                         sum(map(len, contract.local_cases().values())) +
                         sum(len(model.CASES) for model, _ in contract.DRIVER_SUITES.values()))
        for name in ("driver-modify-local", "ordered_first"):
            line = export.line(export.selected(name))
            self.assertEqual(hashlib.sha256(line).hexdigest(), rows[name])
            self.assertEqual(json.loads(line)["history"]["name"], name)
            self.assertEqual(line[-1:], b"\n")
        with self.assertRaisesRegex(ValueError, "expected one history"):
            export.selected("../reports")

    def test_distinct_typed_values_and_field_order(self):
        values = [False, 0, Long(0), 0.0, -0.0, b"", "", None, (), [], set(), frozenset(), {},
                  {"a": 1, "b": -1}, {"b": -1, "a": 1}, Number(0), Contains({}), FreshPassword(),
                  {"$long": "0"}, 2**127, str(2**127)]
        encodings = [export.canonical(export.term(v)) for v in values]
        self.assertEqual(len(encodings), len(set(encodings)))
        self.assertEqual(export.term(FreshPassword()), {"$type": "terms.FreshPassword"})
        self.assertEqual(export.term({2, 1}), export.term(set([1, 2])))
        self.assertEqual(export.term(float("inf")), {"$doubleBits": "7ff0000000000000"})
        with self.assertRaisesRegex(ValueError, "external term"):
            export.term(SimpleNamespace())

    def test_closed_symbolic_case_has_no_endpoint_commentary(self):
        data = export.selected("ordered_first")
        ids = {r["id"]: r for r in data["clauses"]}
        self.assertEqual(ids["client.split_stop"]["status"], "mandatory")
        self.assertIn("exchanges", data["driverPeer"])
        self.assertNotIn("driverPeer", export.selected("driver-modify-local"))
        self.assertNotIn("reference server", str(data))
        rule = contract.rulebook()["client.split_stop"]
        flagged = export.clause({**rule, "mandatoryReview": "new finding"})
        self.assertNotIn("new finding", str(flagged))
        self.assertEqual(flagged, {**export.clause(rule), "status": "mandatoryReview"})
        for key in ("obligation", "evidence"):
            self.assertNotEqual(export.clause({**rule, key: []}), export.clause(rule))

    def test_changes_in_content_under_the_same_name_are_rejected_before_io(self):
        real = client_modify.snapshots()
        start = real.steps[0]
        changes = (replace(start, request={**start.request, "settingsSlot": 1}),
                   replace(start, expect=Contains({"success": False})))
        args = SimpleNamespace(suite="modify-options", case=real.name, target="memory", offline=True)
        for step in changes:
            fake = replace(real, steps=(step, *real.steps[1:]))
            with patch.object(run, "selected", return_value=[fake]), patch.object(run.targets, "binary_for") as binary:
                with self.assertRaisesRegex(ValueError, "review changed histories"):
                    run.run(args)
                binary.assert_not_called()
            with patch.object(driver_model, "local_plans", return_value=[fake]), \
                    patch.object(driver_model.driver, "compile_adapter") as compile_adapter:
                with self.assertRaisesRegex(ValueError, "review changed histories"):
                    driver_model.run(SimpleNamespace(suite="local", case=real.name, offline=True))
                compile_adapter.assert_not_called()

    def test_manifest_is_canonical_and_complete(self):
        rows = {"x": "0" * 64, "y": "1" * 64}
        data = export.manifest(rows)
        first, second = data.splitlines(True)
        self.assertEqual(export.parse(data), rows)
        for bad in ("", data + first, second + first, data[:-1], data[1:], data.replace("  x", "  ../x")):
            with self.assertRaises(ValueError):
                export.parse(bad)
        item = (None, client_modify.snapshots(), ())
        with self.assertRaisesRegex(ValueError, "duplicate"):
            export.hashes([item, item])
        with self.assertRaisesRegex(ValueError, "review changed histories"):
            export.verify([item], complete=True)
