"""Bounded same-version commands and independent administrative selection checks."""

from dataclasses import replace
import unittest

import contract
import ledger
from mongo80 import declared_administration as cases, node_admin, stable_client
from mongo80.terms import Binary, Bind, Kind, Number, same_pattern


class AdministrativeDeclarations(unittest.TestCase):
    def test_command_types_and_monitored_calls(self):
        plans = list(cases.histories(driver=False))
        clients = list(cases.histories(driver=True))
        self.assertEqual((len(plans), len(clients)), (9, 9))
        ledger.options(plans)
        for raw, client in zip(plans, clients, strict=True):
            self.assertEqual(client.name, "driver-" + raw.name)
            self.assertEqual([s.command for s in raw.steps], [s.command for s in client.steps])
            self.assertTrue(any(s.expect.fields["ok"] == Number(0) for s in raw.steps))

    def test_reject_a_version_change_even_with_the_same_confirmation(self):
        for driver in (False, True):
            plan = cases.confirmation(driver=driver)
            if driver:
                plan, = stable_client.ordinary([plan])
            old, bad, before, confirm, after = plan.steps
            self.assertTrue(same_pattern(old, before) and same_pattern(before, after))
            self.assertEqual(bad.request.get("command", bad.request)["confirm"], Binary(b"wrong"))
            body = confirm.request.get("command", confirm.request)
            self.assertEqual(body[node_admin.FCV], "8.0")
            changed = {**body, node_admin.FCV: "7.0"}
            request = {**confirm.request, "command": changed} if driver else changed
            invalid = replace(plan, steps=(old, bad, before, replace(confirm, request=request), after))
            with self.assertRaisesRegex(ValueError, "invalid private node administration"):
                contract.validate([invalid], {}, "client" if driver else "wire")

    def test_metadata_errors_are_inside_an_accepted_strict_report(self):
        bad, strict, loose = cases.api_version("test").steps[-3:]
        self.assertEqual(bad.expect.fields["ok"], Number(0))
        self.assertEqual(strict.expect.fields["ok"], Number(1))
        error, = strict.expect.fields["apiVersionErrors"].members
        self.assertEqual(error.fields["code"], Number(323, True))
        self.assertEqual(loose.expect.fields["apiVersionErrors"].members, [])

    def test_scans_include_the_first_record_over_the_bound(self):
        for plan, values in zip(cases.sizes("test"), ((2, 192), (1, 64)), strict=True):
            _, bad, local, again, admin, full, _ = plan.steps
            self.assertNotEqual(bad.request["$db"], again.request["$db"])
            self.assertTrue(same_pattern(local.expect, admin.expect))
            self.assertTrue(local.expect.fields["maxReached"])
            for key, expected, total in zip(("numObjects", "size"), values, (3, 384), strict=True):
                self.assertEqual(local.expect.fields[key], Number(expected, True))
                self.assertEqual(full.expect.fields[key], Number(total, True))

    def test_no_suffix_credit_for_a_missing_hash(self):
        plan = cases.shape("test")
        self.assertEqual(plan.steps[4].expect.fields["queryShapeHash"], Bind(
            cases.query_settings.IDENTITY.name, Kind.HEX))
        self.assertFalse(cases.independent(plan, 5))
