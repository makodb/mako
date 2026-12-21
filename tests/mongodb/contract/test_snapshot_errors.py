from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import snapshot_errors as model
from mongo80.terms import Ref, Unsupported, Violation, check


def rejection(plan):
    call, = (step for step in plan.steps if model.RULE in step.rules)
    return call


class SnapshotRejectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.snapshot_rejections()
        cls.rules = contract.rulebook()

    def test_topology_and_operation_match_the_published_rejections(self):
        rows = sources.rows("snapshot_errors")
        self.assertEqual([r["method"] for r in rows], list(model.SINGLE + model.REPLICA))
        self.assertEqual([p.profile for p in self.plans], ["standalone"] * 3 + ["replica"] * 9)
        first, *rest = rows
        with self.assertRaises(Unsupported):
            model.program({**first, "suite": model.UNSUPPORTED})
        with self.assertRaises(Unsupported):
            model.program({**rest[-1], "arguments": {"session": "session0", "command": {"ping": 1}}})

    def test_server_code_and_two_callbacks_are_required(self):
        for plan in self.plans:
            step = rejection(plan)
            result = step.expect.fields
            self.assertIs(result["success"], False)
            first, failed = result["callbacks"]
            self.assertEqual([first["phase"], failed["phase"]], ["started", "failed"])
            command = first["calls"]["mongoc_apm_command_started_get_command"]
            self.assertEqual(command.fields["readConcern"], {"level": "snapshot"})
            self.assertIn("txnNumber", command.absent)
            session, = (s.expect.fields["lsid"]["id"] for s in plan.steps if "client.session_id" in s.rules)
            self.assertEqual(command.fields["lsid"], {"id": Ref(session.name)})
            binds = {}
            check(failed["calls"]["mongoc_apm_command_failed_get_reply"],
                  {"ok": 0, "code": 72, "errmsg": "rejected"}, binds)
            issue = {"domain": "server", "code": 72, "message": "rejected"}
            check(result["error"], issue, binds)
            for bad in (dict(issue, domain="command"), dict(issue, code=73), dict(issue, message="")):
                with self.assertRaises(Violation):
                    check(result["error"], bad, binds)

    def test_rejected_operation_preserves_the_seed_and_the_session_boundary(self):
        for plan, row in zip(self.plans, sources.rows("snapshot_errors"), strict=True):
            after = plan.steps[-1]
            self.assertEqual(after.command, "find")
            self.assertNotIn("useSession", after.request)
            self.assertIn("client.session_end", plan.steps[-2].rules)
            self.assertEqual(after.expect.fields["rows"], row["documents"])
            changed = replace(after, request={**after.request, "useSession": True})
            with self.assertRaisesRegex(ValueError, "snapshot rejection"):
                contract.validate([replace(plan, steps=(*plan.steps[:-1], changed))], self.rules, "client")

    def test_generic_command_is_limited_to_the_registered_catalog_probe(self):
        plan = self.plans[-1]
        step = rejection(plan)
        self.assertEqual(step.request["api"], "mongoc_database_command_with_opts")
        modified = replace(step, request={**step.request, "command": {"ping": 1}})
        with self.assertRaisesRegex(ValueError, "snapshot rejection"):
            bad = replace(plan, steps=tuple(modified if s is step else s for s in plan.steps))
            contract.validate([bad], self.rules, "client")
