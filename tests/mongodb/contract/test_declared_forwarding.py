"""Check internal arguments without changing the connection or accepted control."""

import unittest

from mongo80 import exchange, forwarded_options as forwarded, legacy_fields
from mongo80.option_pairs import malformed
from mongo80.terms import Long, Number, Undefined


class InternalArguments(unittest.TestCase):
    def test_exchange_rejects_each_declared_field_without_opening_cursors(self):
        hello, seed, *bad, control, first, second = exchange.field_types().steps
        self.assertIn("internalClient", hello.request)
        self.assertEqual(seed.command, "insert")
        paths = ["exchange", *("exchange." + k for k in control.request["exchange"])]
        self.assertEqual(len(paths), 8)
        for path, step in zip(paths, bad, strict=True):
            self.assertEqual(step.request, malformed(control.request, path))
            self.assertTrue({"cursor", "cursors"}.issubset(step.expect.absent))
            self.assertEqual(step.expect.fields["ok"], Number(0))
        self.assertEqual(len(control.expect.fields["cursors"]), 2)
        for read in (first, second):
            self.assertEqual(read.command, "getMore")
            self.assertEqual(read.expect.fields["cursor"].fields["id"], Long(0))

    def test_private_commands_change_only_one_leaf(self):
        for plan in forwarded.histories():
            _, _, *commands, tail = plan.steps
            settings = plan.name.startswith("forward_planner_")
            original = (forwarded.settings if settings else forwarded.runtime)(commands[-1].command)
            valid = next(s for s in original.steps if
                         {"forward.variables", "forward.settings"}.intersection(s.rules))
            errors = [s for s in commands if any(k.startswith("declaration.") for k in s.rules)
                      or "legacy.constant_type" in s.rules]
            paths = (["querySettings", "querySettings.queryFramework", "querySettings.indexHints"]
                     if settings else ["runtimeConstants"])
            expected = [malformed(valid.request, path) for path in paths]
            if settings:
                expected.extend(malformed(valid.request, "querySettings.reject", v)
                                for v in (None, Undefined(), "abc"))
            else:
                expected.extend(malformed(valid.request, "runtimeConstants." + k, v)
                                for k, v in legacy_fields.WRONG.items())
                self.assertTrue(all(s.expect.fields["code"] == Number(14, True) for s in errors[1:]))
            self.assertEqual([s.request for s in errors], expected)
            self.assertTrue(all(s.on_member for s in errors))
            self.assertFalse(tail.on_member)
            self.assertEqual([s for s in plan.steps if s not in errors and
                              not ("forward.final" in s.rules and s is not tail)], list(original.steps))
