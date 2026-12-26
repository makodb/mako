import unittest

from mongo80 import operation_access as cases, replica
from mongo80.terms import Violation, check


class OperationAccess(unittest.TestCase):
    def setUp(self):
        plan = cases.run()
        self.assertEqual(plan.profile, replica.SECURE)
        self.calls = [s for s in plan.steps if s.command == "currentOp"]

    def test_authentication_precedes_own_operations_exception(self):
        anonymous = self.calls[0]
        self.assertNotIn("clientSlot", anonymous.request)
        self.assertIs(anonymous.request["command"]["$ownOps"], True)
        denied = {"ok": 0, "code": 13, "errmsg": "unauthorized"}
        self.assertEqual(sum(not s.expect.fields["success"] for s in self.calls), 5)
        for s in self.calls:
            if not s.expect.fields["success"]:
                reply = s.expect.fields["reply"]
                check(reply, denied, {})
                for extra in ({"code": 2}, {"inprog": []}):
                    with self.assertRaises(Violation):
                        check(reply, {**denied, **extra}, {})

    def test_explicit_own_operations_cannot_disclose_a_peer(self):
        limited = [s for s in self.calls if s.request.get("clientSlot") == 1]
        self.assertEqual(len(limited), 10)
        caller = {"effectiveUsers": cases.principal(cases.LIMITED), "active": True}
        peer = {"effectiveUsers": cases.principal(cases.OBSERVER), "active": False}
        for group in (limited[:5], limited[5:]):
            flag_types = [type(s.request["command"].get("$ownOps")) for s in group]
            self.assertEqual(flag_types, [bool, bool, int, type(None), bool])
            for s in (group[1], group[2], group[-1]):
                rows = s.expect.fields["reply"].fields["inprog"]
                check(rows, [caller], {})
                for invalid in ([], [peer], [caller, peer], [{**caller, "active": False}]):
                    with self.assertRaises(Violation):
                        check(rows, invalid, {})

    def test_monitor_sees_idle_peer_only_when_requested(self):
        off, on, after, own = [s for s in self.calls if s.request.get("clientSlot") == 2]
        self.assertEqual(off.request, after.request)
        self.assertEqual(on.request["command"], {**off.request["command"], "$all": True})
        peer = {"effectiveUsers": cases.principal(cases.LIMITED), "active": False}
        idle = on.expect.fields["reply"].fields["inprog"]
        check(idle, [{"active": False}, peer], {})
        for rows in ([], [{"active": False}], [peer, {"active": True}]):
            with self.assertRaises(Violation):
                check(idle, rows, {})
        for step in (off, after, own):
            with self.assertRaises(Violation):
                check(step.expect.fields["reply"].fields["inprog"], [peer], {})
