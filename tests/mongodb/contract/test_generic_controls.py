"""Require the intended field to be the only change in each new control."""

import unittest

import option_evidence
from mongo80 import request_metadata, shared_arguments, stable
from mongo80.terms import Number


class GenericControls(unittest.TestCase):
    def contrast(self, path, bad, valid):
        self.assertEqual((bad.command, bad.on_member), (valid.command, valid.on_member))
        self.assertEqual(bad.expect.fields["ok"], Number(0))
        self.assertEqual(valid.expect.fields["ok"], Number(1))
        self.assertTrue(option_evidence.only_change(bad.request, valid.request, path), path)

    def test_internal_clocks_audit_user_roles_and_client(self):
        clocks, *plans = shared_arguments.comparisons()
        intro, config, topology, echo, public = clocks.steps
        self.assertTrue(intro.on_member and echo.on_member)
        self.assertFalse(public.on_member)
        for field, bad in (("$configTime", config), ("$topologyTime", topology)):
            self.contrast(field, bad, echo)
            self.assertEqual(echo.request[field].name, intro.expect.fields[field].name)
        fields = ("$client", "$audit.$impersonatedRoles", "$audit.$impersonatedUser", "help", "usesDefaultMaxTimeMS")
        for field, plan in zip(fields, plans, strict=True):
            seed, greeting, bad, valid, final = plan.steps
            self.assertTrue(greeting.on_member and valid.on_member)
            self.assertFalse(seed.on_member or final.on_member)
            self.contrast(field, bad, valid)
            self.assertEqual(valid.expect, final.expect)

    def test_preference_counts_and_read_concern_rows(self):
        plans = {p.name: p for p in request_metadata.histories()}
        for label, key in (("tags", "tags"), ("secondary", "mode"), ("bound", "maxStalenessSeconds"),
                           ("hedged", "hedge"), ("pretarg", "$_isPretargeted")):
            _, bad, valid, read = plans["pref_" + label].steps
            self.contrast("$readPreference." + key, bad, valid)
            self.assertEqual(valid.expect.fields["n"], Number(2, True))
            self.assertEqual(read.request["$readPreference"], valid.request["$readPreference"])
        _, _, level, origin, control, plain = plans["shared_concern_supplied"].steps
        self.contrast("readConcern.level", level, control)
        self.contrast("readConcern.provenance", origin, control)
        self.assertEqual(control.expect, plain.expect)

    def test_api_parameters_and_an_ordinary_ping(self):
        plan, = stable.parameter_types()
        self.assertEqual(len(plan.steps), 7)
        for i, key in enumerate(stable.API_KEYS):
            self.contrast(key, *plan.steps[i * 2:i * 2 + 2])
        self.assertFalse(set(stable.API_KEYS).intersection(plan.steps[-1].request))
