from dataclasses import replace
from unittest import TestCase

import contract
from mongo80 import renames as mv
from mongo80.terms import Binary, Long, Violation, check


class RenameTests(TestCase):
    def test_conflicts_retain_identities_then_replace(self):
        plan = mv.same("replace", occupied=True)
        a, b = Binary(b"a" * 16, 4), Binary(b"b" * 16, 4)
        env = {}
        ids = [a, b, a, b, a, b, None, a]
        for step, identity in zip((s for s in plan.steps if s.command == "listCollections"), ids, strict=True):
            name = step.request["filter"]["name"]
            namespace = step.request["$db"] + ".$cmd.listCollections"
            row = {"name": name, "type": "collection", "info": {"uuid": identity}}
            rows = [row] if identity is not None else []
            check(step.expect, {"ok": 1, "cursor": {"id": Long(0), "ns": namespace, "firstBatch": rows}}, env)
        rejected, false, replace_target = [s for s in plan.steps if s.command == "renameCollection"]
        self.assertNotIn("dropTarget", rejected.request)
        self.assertIs(false.request["dropTarget"], False)
        self.assertIs(replace_target.request["dropTarget"], True)
        for bad in (rejected, false):
            with self.assertRaises(Violation):
                check(bad.expect, {"ok": 1}, {})
        target = plan.steps[-2].expect.fields["cursor"].fields["firstBatch"]
        with self.assertRaises(Violation):
            check(target, [{"name": "sold", "type": "collection", "info": {"uuid": b}}], env)

    def test_reopen_can_keep_only_the_bound_source_identity(self):
        plan = mv.same("restart", occupied=True, restart=True)
        restart, = [s for s in plan.steps if s.reopen_before]
        self.assertEqual(restart.preserve, ("original",))
        bad = tuple(replace(s, preserve=("destination",)) if s.reopen_before else s for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "invalid persistent identity"):
            contract.validate([replace(plan, steps=bad)], contract.rulebook())

    def test_live_cursor_and_series_are_protected(self):
        closed, = [s for s in mv.same("invalidate", cursor=True).steps if s.command == "getMore"]
        with self.assertRaises(Violation):
            check(closed.expect, {"ok": 1}, {})
        for plan in mv.boundaries():
            attempt, = [s for s in plan.steps if s.command == "renameCollection"]
            with self.assertRaises(Violation):
                check(attempt.expect, {"ok": 1}, {})
            self.assertIn("find", [s.command for s in plan.steps[plan.steps.index(attempt) + 1:]])

    def test_local_boundary_histories_own_disjoint_namespaces(self):
        namespaces = set()
        for plan in mv.boundaries():
            if plan.profile != "replica":
                continue
            source, destination = (plan.steps[3].request[key] for key in ("renameCollection", "to"))
            self.assertFalse(namespaces.intersection((source, destination)))
            namespaces.update((source, destination))
            for step in (plan.steps[2], plan.steps[4]):
                self.assertEqual(step.request["$db"] + "." + step.request["filter"]["name"], destination)
                self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], [])
        self.assertEqual(len(namespaces), 4)

    def test_driver_local_and_remote_failures_keep_the_old_handle(self):
        free, conflict, cross = mv.clients()
        invalid = free.steps[1]
        result = {"name": invalid.request["collection"], "success": False,
                  "error": {"invalidNamespace": True, "message": "invalid"}, "events": []}
        check(invalid.expect, result, {})
        for bad in ({"events": [{}]}, {"name": invalid.request["newName"]}):
            with self.assertRaises(Violation):
                check(invalid.expect, {**result, **bad}, {})
        denied, replaced = conflict.steps[-2:]
        self.assertEqual(denied.expect.fields["name"], denied.request["collection"])
        self.assertEqual(replaced.expect.fields["name"], replaced.request["newName"])
        cmd, after = cross.steps[-1].expect.fields["events"]
        self.assertEqual((cmd["database"], after["database"]), ("admin", "archive"))
        self.assertIn("dropTarget", cmd["command"].absent)
        self.assertEqual(after["command"].fields["find"], cross.steps[-1].request["newName"])
