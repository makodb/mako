"""The wrong selector must not disturb the original cursor or change command scope."""

from dataclasses import replace
import unittest
from unittest.mock import patch

import driver
import ledger
import option_evidence
import run
from mongo80 import declared_sessions as s, stable_client
from mongo80.terms import Binary, Kind, Long, Number, Ref, Violation, check, resolve, same_pattern


class SessionDeclarations(unittest.TestCase):
    def test_scope_and_cursor_survival(self):
        subjects = list(s.fields())
        self.assertEqual(len(set(subjects)), 31)
        plans = list(s.histories(driver=False))
        totals, _ = ledger.options(plans)
        self.assertEqual(totals["syntaxPathsWithRejection"], 19)
        for (command, field), plan in zip(subjects, plans, strict=True):
            with self.subTest(command=command, field=field):
                start, seed, opened, bad, more, valid, read = plan.steps[:7]
                self.assertEqual([x.command for x in plan.steps[:7]],
                                 ["startSession", "insert", "find", command, "getMore", command, "find"])
                self.assertTrue(option_evidence.only_change(bad.request, valid.request, s.key(command, field)))
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                owner = start.expect.fields["id"].fields["id"]
                self.assertTrue(owner.fresh)
                self.assertEqual(seed.request["lsid"], {"id": Ref(owner.name, Kind.UUID)})
                self.assertEqual(opened.request["lsid"], more.request["lsid"])
                cursor = opened.expect.fields["cursor"].fields
                self.assertEqual(more.request["getMore"].name, cursor["id"].name)
                rows = more.expect.fields["cursor"].fields
                self.assertEqual(rows["id"], Long(0))
                expected = sorted(seed.request["documents"], key=lambda row: row["_id"])
                self.assertEqual(cursor["firstBatch"] + rows["nextBatch"], expected)
                self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], expected)
                with self.assertRaises(Violation):
                    check(rows["nextBatch"], [], {})

    def test_valid_parent_and_child_responses_are_distinct(self):
        for (command, field), plan in zip(s.fields(), s.histories(driver=False), strict=True):
            control = plan.steps[5]
            value, = control.request[command]
            self.assertTrue(value)
            if command == s.PATTERNS:
                self.assertTrue("lsid" in value or value == {"uid": s.UNUSED_UID})
            if field.split(".")[-1] in s.CHILD and command != "refreshSessions":
                self.assertEqual(control.expect.fields["code"], 72)
                parent, after = plan.steps[7:9]
                self.assertEqual(parent.command, command)
                self.assertEqual(parent.expect.fields["ok"], Number(1))
                self.assertTrue(same_pattern(plan.steps[6], after))
                child = value.get("lsid", value)
                owner, = parent.request[command]
                self.assertEqual(owner.get("lsid", owner), {k: child[k] for k in ("id", "uid")})
                if command == "endSessions":
                    self.assertEqual(plan.steps[-1], after)
                else:
                    self.assertEqual(plan.steps[-1].command, "endSessions")
            else:
                self.assertEqual(control.expect.fields["ok"], Number(1))
            self.assertFalse(run.independent_tail(plan, 3))

    def test_incremental_driver_gets_owner_from_the_current_session(self):
        actual = Binary(bytes(range(16)), 4)
        clients = stable_client.ordinary(s.histories(driver=True))
        for (command, field), plan in zip(s.fields(), clients, strict=True):
            first, _, bad, read, valid, after = plan.steps[:6]
            env = {}
            binding = first.expect.fields["reply"].fields["id"].fields["id"]
            check(binding, actual, env)
            selector = resolve(valid.request, env)["command"][command][0]
            if command != s.DIRECT and not (command == s.PATTERNS and field == "uid"):
                self.assertEqual(selector.get("lsid", selector)["id"], actual)
            self.assertFalse(bad.expect.fields["success"])
            self.assertTrue(same_pattern(read.expect, after.expect))
            self.assertTrue(option_evidence.only_change(
                bad.expect.fields["events"][0]["command"].fields,
                valid.expect.fields["events"][0]["command"].fields, s.key(command, field)))
            self.assertFalse(run.independent_tail(plan, 1))

    def test_adapter_rejects_unregistered_session_selector(self):
        plan = next(stable_client.ordinary(s.histories(driver=True)))
        self.assertTrue(run.independent_tail(plan, 3))
        with patch.object(driver, "_bound_calls") as active:
            with self.assertRaises(ValueError):
                driver.live_session_selector(None, 22081, replace(plan, steps=plan.steps[1:]), {})
            active.assert_not_called()
            driver.live_session_selector(None, 22081, plan, {})
            active.assert_called_once_with(None, 22081, plan, {})
