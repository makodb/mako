from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import contract
from mongo80 import fields, query_settings, replica
from mongo80.terms import Long, Ref, Violation, check, resolve
import run
import sources
import targets


class QuerySettingsTests(unittest.TestCase):
    def test_extraction_maps_nested_options_and_both_containers(self):
        table, = next(c["tables"] for c in sources.rows("commands") if c["command"] == "setQuerySettings")
        self.assertEqual(table["types"]["161"], "document or string")
        self.assertEqual(table["types"]["238"], "bson type")
        row = {"ns": {"db": "orders", "coll": "items"}, "allowedIndexes": ["by_x"]}
        for hints in ([row], row):
            doc = {"settings": {"indexHints": hints, "comment": 1}, "comment": 2}
            for field, value in (("indexHints.ns.db", "orders"), ("indexHints.allowedIndexes", ["by_x"]),
                                 ("comment", 1)):
                path = fields.locate("setQuerySettings", 156, 238, field)[1]
                self.assertEqual(fields.values(doc, path), [value])

    def test_debug_and_hash_must_agree_with_creation(self):
        s = query_settings.Settings("audit")
        s.reject()
        s.inventory(debug=True)
        s.inventory()
        created, debug, plain = s.finish().steps[-3:]
        env = {}
        row = {"queryShapeHash": "AB33", "settings": {"reject": True}, "representativeQuery": s.shape(2)}
        check(created.expect, {"ok": 1, **row}, env)

        def reply(doc):
            return {"ok": 1, "cursor": {"ns": "admin.$cmd.aggregate", "id": Long(0), "firstBatch": [doc]}}

        details = {"cmdNs": s.namespace, "command": "find", "sort": {"y": 1, "_id": 1},
                   "filter": {"x": {"$gt": "?number"}}}
        check(plain.expect, reply(row), env)
        check(debug.expect, reply({**row, "debugQueryShape": details}), env)
        for changes in ({"queryShapeHash": "AB34"}, {"settings": {"reject": False}},
                        {"debugQueryShape": details}, {"representativeQuery": s.shape(9)}):
            with self.assertRaises(Violation):
                check(plain.expect, reply({**row, **changes}), env)
        with self.assertRaises(Violation):
            check(debug.expect, reply(row), env)

    def test_query_shape_rejection_is_scoped_and_reversible(self):
        for command in ("find", "aggregate", "distinct"):
            history = query_settings.rejected(command)
            denied, = [s for s in history.steps if "shape.rejected" in s.rules]
            self.assertEqual(denied.command, command)
            check(denied.expect, {"ok": 0, "errmsg": "rejected", "code": 411}, {})
            with self.assertRaises(Violation):
                check(denied.expect, {"ok": 0, "errmsg": "denied", "code": 13}, {})
            reads = [s for s in history.steps if "shape.read" in s.rules]
            self.assertEqual(len(reads), 2 if command == "find" else 1)
            self.assertEqual(reads[-1].expect.fields["ok"].value, 1)
        failed = query_settings.reset(only_flag=True)
        self.assertTrue(any("shape.rejected" in s.rules for s in failed.steps))
        enabled = query_settings.reset(only_flag=False)
        self.assertFalse(any("shape.rejected" in s.rules for s in enabled.steps))

    def test_settings_precede_hints_only_until_removed(self):
        plan = query_settings.precedence()
        allowed, _, refused = plan.steps[-3:]
        self.assertEqual(allowed.request, refused.request)
        self.assertEqual(allowed.expect.fields["ok"].value, 1)
        self.assertEqual(refused.expect.fields["ok"].value, 0)

    def test_private_replica_and_typed_identity_across_restart(self):
        for profile, group in run.deployments(run.selected("query-settings", None)):
            if profile == "replica":
                self.assertEqual(len(group), 2)
                self.assertEqual(group[0].name, replica.BOOTSTRAP)
        history = query_settings.recovery()
        waits = [s for s in history.steps if s.reopen_before]
        self.assertEqual([s.preserve for s in waits], [("shape_id",), ()])
        self.assertEqual([s.command for s in waits], ["hello", "hello"])
        invalid = replace(waits[0], preserve=("cursor",))
        altered = replace(history, steps=tuple(invalid if s is waits[0] else s for s in history.steps))
        with self.assertRaisesRegex(ValueError, "replica recovery"):
            contract.validate([altered], contract.rulebook())
        self.assertFalse(fields.compatible("string", Ref("untyped")))
        with self.assertRaises(Violation):
            resolve(query_settings.IDENTITY, {"shape_id": "not-hex"})

    def test_replica_reopen_preserves_port_and_memory_excludes_recovery(self):
        deployment = targets.Deployment("durable", "adapter", "temp", "replica")
        process = Mock()
        process.wait.return_value = -9
        deployment.endpoint = targets.Endpoint(process, 1234)
        with patch.object(deployment, "_start") as start:
            deployment.reopen()
        start.assert_called_once_with(1234)
        with self.assertRaisesRegex(ValueError, "persistent target"):
            run.run(SimpleNamespace(suite="query-settings", target="memory", case="indexes_shape_restart"))
