"""Corrected URI inputs preserve the missing operations without counting them as originals."""

from collections import Counter
from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import driver_tail
import sources
from mongo80 import uri_controls as cases, uri_parser, uri_release
from mongo80.terms import same_pattern


class UriControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("uri_cases")
        cls.selected = [r for r in cls.rows if cases.selects(r)]

    def test_one_program_per_missing_handle_with_the_same_later_apis(self):
        originals = deepcopy(self.selected)
        names, calls = set(), Counter()
        specifications = contract.local_cases()
        expected = {p.name for p in specifications[uri_parser.SUITE]
                    if (condition := driver_tail.conditions().get((p.name, 1))) and condition.missing_uri}
        self.assertEqual({uri_parser.program(r).name for r in self.selected}, expected)
        for row in self.selected:
            self.assertFalse(uri_release.release_case(row).steps[0].expect.fields["success"])
            original = uri_parser.program(row)
            *contexts, plan = cases.controls(row)
            self.assertNotEqual(original.name, plan.name)
            self.assertEqual(plan.profile, "driver-local")
            self.assertNotIn(plan.name, names)
            names.add(plan.name)
            before = original.steps[0].request["uri"]
            self.assertNotEqual(plan.steps[0].request["uri"], before)
            self.assertTrue(plan.steps[0].expect.fields["success"])
            self.assertFalse(plan.steps[0].expect.fields["warned"])
            self.assertEqual(plan.steps[1].expect.fields["value"], plan.steps[0].request["uri"])
            self.assertEqual(plan.steps[-1].request["api"], "mongoc_uri_destroy")
            remainder = iter(plan.steps[1:])
            for step in original.steps[1:]:
                self.assertTrue(any(same_pattern(s.request, step.request) for s in remainder))
                calls[step.request["api"]] += 1
            if contexts:
                bad, = contexts
                rejected, = bad.steps
                self.assertFalse(rejected.expect.fields["success"])
                self.assertEqual(rejected.request["uri"].rsplit("=", 1)[0], plan.steps[0].request["uri"].rsplit("=", 1)[0])
                self.assertTrue(rejected.request["uri"].endswith("&" + before.split("?")[-1]))
        self.assertEqual(originals, self.selected)
        self.assertEqual((len(names), sum(calls.values())), (32, 91))
        self.assertEqual(calls["mongoc_uri_destroy"], 32)
        programs = specifications[cases.SUITE]
        self.assertEqual((len(programs), sum(len(p.steps) for p in programs)), (34, 157))

    def test_accepted_sibling_examples_supply_the_typed_values(self):
        positive = [r for r in self.rows if not r["skip"] and not r["exceptions"] and r["valid"]]
        for field, value in cases.VALUES.items():
            self.assertTrue(any(same_pattern(v, value) for row in positive
                                for k, v in (row.get("options") or {}).items() if k.lower() == field.lower()), field)
        for row in self.selected:
            text = row["uri"]
            if row["exceptions"] == ["dotted"]:
                old, new = text.rsplit("/", 1), cases.dotted(row)["uri"].rsplit("/", 1)
                self.assertEqual(new, [old[0], old[1].replace(".", "_")])
            if row["exceptions"] == ["canonical"]:
                replacement = cases.canonical(row)["uri"]
                start, rest = text.split(cases.CANONICAL + ":")
                self.assertEqual(replacement.split(cases.CANONICAL + ":")[0], start)
                self.assertEqual(rest.partition(",")[2], replacement.split(cases.CANONICAL + ":")[1].partition(",")[2])

    def test_adapter_takes_only_registered_local_inputs(self):
        plan = contract.local_cases()[cases.SUITE][0]
        with patch.object(driver, "_invoke_direct") as invoke:
            with self.assertRaises(ValueError):
                driver.invoke_parser(None, replace(plan, steps=plan.steps[:-1]))
            invoke.assert_not_called()
            driver.invoke_parser(None, plan)
            invoke.assert_called_once_with(None, plan, "--parse-uri", "URI parser")
