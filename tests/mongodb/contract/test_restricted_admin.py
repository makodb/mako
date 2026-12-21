from dataclasses import replace
import unittest

import contract
from mongo80 import restricted_admin as admin
from mongo80.terms import Number


class RestrictedAdministration(unittest.TestCase):
    def test_public_probes_do_not_replay_anything(self):
        anonymous, router, client = contract.compile_plans("restricted-admin")
        self.assertEqual(anonymous.profile, "secure")
        self.assertEqual(client.profile, "secure")
        self.assertEqual([s.command for s in anonymous.steps],
                         ["hello", admin.APPLY, "hello", admin.CLEANUP, "hello"])
        for plan in (anonymous, client):
            for step in plan.steps:
                if step.command in (admin.APPLY, admin.CLEANUP):
                    wire = plan is anonymous
                    req = step.request if wire else step.request["command"]
                    if step.command == admin.APPLY:
                        self.assertIs(type(req[step.command]), int)
                        self.assertEqual(req[step.command], 1)
                        self.assertEqual(set(req), {admin.APPLY, "$db"} if wire else {admin.APPLY})
                    else:
                        self.assertTrue(req[step.command].endswith(".reports"))
                    reply = step.expect if wire else step.expect.fields["reply"]
                    self.assertEqual(reply.fields["ok"], Number(0))
        self.assertEqual([s.command for s in client.steps[-4:]], [admin.APPLY, "find", admin.CLEANUP, "find"])
        self.assertEqual(router.steps[-4].command, "aggregate")
        self.assertEqual(router.steps[-3].request, {admin.CLEANUP: "items", "$db": "admin"})
        self.assertEqual(router.steps[-2], router.steps[-4])
        self.assertEqual(router.steps[-1].command, "find")

    def test_modified_requests_are_rejected_before_opening_a_connection(self):
        for plan in contract.compile_plans("restricted-admin"):
            client = "api" in plan.steps[0].request
            for i, step in enumerate(plan.steps):
                if step.command not in (admin.APPLY, admin.CLEANUP):
                    continue
                request = dict(step.request)
                field = {step.command: None}
                if client:
                    request["command"] = field
                else:
                    request.update(field)
                steps = list(plan.steps)
                steps[i] = replace(step, request=request)
                bad = replace(plan, steps=tuple(steps))
                with self.assertRaisesRegex(ValueError, "unexpected restricted administration"):
                    contract.validate([bad], contract.rulebook(), "client" if client else "wire")
