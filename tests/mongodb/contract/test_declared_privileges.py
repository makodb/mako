"""Every malformed role command is checked against the original unassigned role."""

import unittest

import option_evidence
from mongo80 import declared_privileges as p, stable_client
from mongo80.terms import Binary, Number, Violation, check, same_pattern


def cases(plan):
    return [(i, s) for i, s in enumerate(plan.steps) if s.expect.fields["ok"] == Number(0)]


class DeclaredPrivileges(unittest.TestCase):
    def test_seven_independent_paths_on_each_command(self):
        raw = list(p.histories(driver=False))
        self.assertEqual(len(raw), 28)
        for command in p.COMMANDS:
            for path in p.FIELDS:
                plan = p.history(command, path, driver=False)
                first, bad = cases(plan)[0]
                control, final, drop, cleanup = plan.steps[-4:]
                self.assertEqual(bad.command, command)
                self.assertEqual(control.command, command)
                self.assertTrue(option_evidence.only_change(
                    bad.request, control.request, "privileges[]." + path))
                self.assertEqual(final.command, "rolesInfo")
                self.assertEqual(drop.command, "dropRole")
                self.assertEqual(drop.request["dropRole"], control.request[command])
                self.assertEqual(cleanup.expect.fields["roles"], [])
                self.assertEqual(final.expect.fields["roles"][0].fields["roles"], [])
                saved = plan.steps[first - 1]
                self.assertFalse(same_pattern(saved.expect, final.expect))
                for index, step in cases(plan):
                    self.assertTrue(same_pattern(plan.steps[index + 1], saved))
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 0, "code": 2, "errmsg": "X", "roles": []}, {})

    def test_missing_and_conflicting_fields(self):
        conflicts = list(p.conflicts())
        self.assertEqual(len(conflicts), 11)
        for command in p.COMMANDS:
            for field in ("actions", "resource"):
                plan = p.history(command, field, driver=False)
                bad, missing, *tail = [s for _, s in cases(plan)]
                self.assertEqual(bad.request["privileges"][0][field], Binary(b"wrong"))
                self.assertNotIn(field, missing.request["privileges"][0])
                self.assertEqual(missing.expect.fields["code"], 40414)
                if field == "resource":
                    self.assertTrue(all(s.expect.fields["code"] == 2 for s in tail))
                    self.assertTrue(same_pattern([s.request["privileges"][0]["resource"] for s in tail], conflicts))
                else:
                    mixed, = tail
                    self.assertEqual(mixed.request["privileges"][0]["actions"], ["find", 1])

    def test_only_private_roles_and_matching_c_events(self):
        plans = p.histories(driver=False)
        clients = stable_client.ordinary(p.histories(driver=True))
        for plan, client in zip(plans, clients, strict=True):
            self.assertEqual(client.steps[-1].expect.fields["reply"].fields["roles"], [])
            for step, call in zip(plan.steps, client.steps, strict=True):
                self.assertIn(call.command, (*p.COMMANDS, "dropRole", "rolesInfo"))
                body = call.request["command"]
                self.assertTrue(body[call.command].startswith("spec_read_scope_typed_c_"))
                self.assertNotEqual(step.request[step.command], body[call.command])
                self.assertEqual(body.get("roles", []), [])
                event, = call.expect.fields["events"]
                self.assertTrue(same_pattern(body, event["command"].fields))
                self.assertEqual(call.expect.fields["success"], step.expect.fields["ok"] == Number(1))
