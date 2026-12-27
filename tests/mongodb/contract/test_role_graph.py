import unittest

from mongo80 import role_graph, role_members, stable_client
from mongo80.terms import Number, Violation, check


class RoleGraph(unittest.TestCase):
    def test_alternate_predicate_is_only_for_complete_empty_pairs(self):
        for driver in (False, True):
            plans = role_members.histories(driver=driver)
            if driver:
                plans = stable_client.ordinary(plans)
            selected = [(p, s) for p in plans for s in p.steps if getattr(s, "review", None)]
            self.assertEqual(len(selected), 2)
            for plan, step in selected:
                self.assertEqual(step.command, "revokeRolesFromRole")
                doc = step.request["command"] if driver else step.request
                item, = doc["roles"]
                self.assertEqual(set(item), {"db", "role"})
                self.assertEqual(list(item.values()).count(""), 1)
                first, second = step.expect, step.review.expect
                if driver:
                    self.assertFalse(first.fields["success"])
                    self.assertTrue(second.fields["success"])
                    self.assertIn("error", second.absent)
                    self.assertEqual(first.fields["events"], second.fields["events"])
                    first, second = first.fields["reply"], second.fields["reply"]
                check(second, {"ok": 1}, {})
                with self.assertRaises(Violation):
                    check(first, {"ok": 1}, {})

    def test_graph_is_unchanged_until_real_removal(self):
        cycle, absent, empty = role_graph.histories(driver=False)
        for plan, count in ((cycle, 7), (absent, 9), (empty, 4)):
            previous = plan.steps[3]
            checks = plan.steps[5:-4:2]
            self.assertEqual(len(checks), count)
            self.assertTrue(all(s == previous for s in checks))
            remove, different, grant, restored = plan.steps[-4:]
            self.assertEqual(remove.command, "revokeRolesFromRole")
            self.assertEqual(grant.command, "grantRolesToRole")
            self.assertNotEqual(previous.expect, different.expect)
            self.assertEqual(previous, restored)
            self.assertTrue(previous.request["showPrivileges"])
        for step in cycle.steps[4:-4:2]:
            self.assertEqual(step.expect.fields["ok"], Number(0))
            self.assertIs(type(step.request["roles"][0]), dict)
        for step in absent.steps[4:-4:2]:
            noop = step.command.startswith("revoke") or step.request.get("grantRolesToRole") == "second"
            self.assertEqual(step.expect.fields["ok"], Number(int(noop)))
        for step in empty.steps[4:-4:2]:
            self.assertIn([], step.request.values())
            self.assertEqual(step.expect.fields["ok"], Number(0))
