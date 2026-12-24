"""Declared command widths, state checks and the binding used by the C adapter."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import driver
import ledger
import option_evidence
import run
from mongo80 import declared_identity as ids, fields, stable_client
from mongo80.terms import Binary, Kind, Long, Number, Ref, Violation, check, resolve, same_pattern


def trials(plan, path):
    return [(i, s) for i, s in enumerate(plan.steps) if fields.values(s.request, path)]


class DeclaredIdentity(unittest.TestCase):
    def test_every_invalid_value_is_followed_by_three_unchanged_observations(self):
        subjects = list(ids.subjects())
        self.assertEqual(len(set(subjects)), 20)
        plans = list(ids.histories(driver=False))
        ledger.options(plans)
        for (command, path), raw in zip(subjects, plans, strict=True):
            attempts = trials(raw, path)
            self.assertEqual(len(attempts), 3 if path in (ids.BULK, ids.UUID) else 4)
            base, _ = attempts[0]
            previous = raw.steps[base - 3:base]
            self.assertEqual([r.command for r in previous], ["listCollections", "listIndexes", "find"])
            _, control = attempts[-1]
            self.assertEqual(control.expect.fields["ok"], Number(1))
            for i, step in attempts[:-1]:
                self.assertEqual(step.command, command)
                self.assertEqual(step.expect.fields["ok"], Number(0))
                self.assertTrue(same_pattern(previous, raw.steps[i + 1:i + 4]))
                self.assertTrue(option_evidence.only_change(step.request, control.request, path))
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1, "n": 0, "writeErrors": [{"index": 0, "code": 14}]}, {})

    def test_mixed_width_is_not_equivalent(self):
        for command in ids.guards.WRITES:
            for path in (ids.SINGLE, ids.VECTOR):
                plan = ids.history(command, path, driver=False)
                values = [s.request[path] for _, s in trials(plan, path)]
                expected = ([Long(7), 7.0, Binary(b"wrong"), 7] if path == ids.SINGLE else
                            [[7, Long(8)], [7, 8.0], Binary(b"wrong"), [7, 8]])
                self.assertTrue(same_pattern(values, expected))
                self.assertEqual(values[0], values[-1])
                self.assertFalse(same_pattern(values[0], values[-1]))

    def test_real_uuid_is_bound_only_after_verified_catalog(self):
        clients = stable_client.ordinary(ids.histories(driver=True))
        for (verb, path), plan in zip(ids.subjects(), clients, strict=True):
            if path not in (ids.UUID, ids.BULK):
                continue
            request = [s.request["command"] for s in plan.steps if fields.values(s.request["command"], path)]
            generic, text, current = request
            bad, = fields.values(generic, path)
            self.assertEqual(len(bad.data), 16)
            self.assertFalse(Kind.UUID.accepts(bad))
            self.assertIsInstance(fields.values(text, path)[0], str)
            ref, = fields.values(current, path)
            self.assertIsInstance(ref, Ref)
            catalog = plan.steps[1].expect.fields["reply"]
            entry, = catalog.fields["cursor"].fields["firstBatch"]
            token = entry.fields["info"].fields["uuid"]
            self.assertEqual(token.name, ref.name)
            self.assertTrue(token.fresh)
            bound = {}
            with self.assertRaises(Violation):
                check(token, bad, bound)
            self.assertEqual(bound, {})
            actual = Binary(bytes(range(16)), 4)
            check(token, actual, bound)
            self.assertEqual(fields.values(resolve(current, bound), path), [actual])

    def test_incremental_adapter_requires_registered_steps_and_initial_binding(self):
        plan = next(stable_client.ordinary(ids.histories(driver=True)))
        self.assertTrue(plan.name.startswith(driver.IDENTITY_PREFIX))
        self.assertFalse(run.independent_tail(plan, 2))
        self.assertTrue(run.independent_tail(plan, 6))
        altered = replace(plan, steps=plan.steps[1:])
        self.assertFalse(run.independent_tail(altered, 6))
        with patch.object(driver, "_bound_calls") as calls:
            with self.assertRaises(ValueError):
                driver.live_identity(None, 22551, altered, {})
            calls.assert_not_called()
            driver.live_identity(None, 22551, plan, {})
            calls.assert_called_once_with(None, 22551, plan, {})
