from dataclasses import replace
import unittest

import contract
import ledger
from mongo80.fields import compatible, user_form, values
from mongo80.terms import fail, ok


class LedgerTests(unittest.TestCase):
    def test_accepted_types_come_from_syntax_when_the_column_is_absent(self):
        stats, rows = ledger.options(contract.compile_plans("all"))
        checks = [r for c in rows.values() for r in c["fields"] if r["role"] in ("option", "argument")]
        self.assertEqual(sum(r["typeChecked"] for r in checks), stats["typeChecked"])
        self.assertEqual([r["path"] for r in checks if r["occurrences"] and not r["typeChecked"]], [])
        for name, path, allowed, rejected in (
                ("dbStats", "freeStorage", [0, 1], [False, -1, 2, 0.0]),
                ("usersInfo", "usersInfo", [1, "viewer", {"forAllDBs": True}], [True, 0, {}, [1]]),
                ("currentOp", "$all", [False, True], [0, 1, "true"]),
                ("moveRange", "min", [{"code": 2}], [2, [], False]),
                ("shutdown", "shutdown", [1], [True, 0, 1.0]),
                ("cloneCollectionAsCapped", "size", [1024], [True, {}]),
                ("drop", "writeConcern", [{"w": 1}], ["majority"]),
                ("rolesInfo", "showPrivileges", [False, True, "asUserFragment"], ["true", "AsUserFragment", 1]),
                ("replSetReconfig", "maxTimeMS", [4000], [True, 0.5])):
            [row] = [f for f in rows[name]["fields"] if f["path"] == path and f["role"] in ("option", "argument")]
            self.assertIn(row["typeRule"], contract.rulebook())
            for value in allowed:
                self.assertIs(compatible(row["effectiveType"], value), True)
            for value in rejected:
                self.assertIs(compatible(row["effectiveType"], value), False)

    def test_collection_scale_has_documented_fractional_input(self):
        fields = contract.coverage(command="collStats")["collStats"]["fields"]
        [scale] = [f for f in fields if f["path"] == "scale"]
        self.assertEqual((scale["line"], scale["typeLabel"]), (91, "int"))
        self.assertEqual(scale["typeRule"], "stats.collection_scale")
        self.assertTrue(compatible(scale["effectiveType"], 4.75))
        self.assertFalse(compatible(scale["effectiveType"], False))

    def test_collectionless_aggregate_is_integer_one(self):
        fields = contract.coverage(command="aggregate")["aggregate"]["fields"]
        [arg] = [f for f in fields if f["path"] == "aggregate"]
        self.assertEqual((arg["line"], arg["typeLabel"]), (86, "string"))
        self.assertEqual(arg["typeRule"], "aggregate.source")
        for value in (1, "items"):
            self.assertTrue(compatible(arg["effectiveType"], value))
        for invalid in (0, 2, True, 1.0, None):
            self.assertFalse(compatible(arg["effectiveType"], invalid))

    def test_bulk_write_concern_type_tracks_both_sources(self):
        fields = contract.coverage(command="bulkWrite")["bulkWrite"]["fields"]
        [wc] = [f for f in fields if f["path"] == "writeConcern"]
        self.assertEqual((wc["line"], wc["typeLabel"]), (274, "string"))
        self.assertEqual((wc["typeRule"], wc["effectiveType"]), ("bulk.concern", "document"))
        self.assertGreater(wc["occurrences"], 0)
        self.assertFalse(compatible(wc["effectiveType"], "majority"))
        self.assertTrue(compatible(wc["effectiveType"], {"w": "majority"}))

    def test_pipeline_type_review_is_specific_to_a_cited_row(self):
        fields = contract.coverage(command="bulkWrite")["bulkWrite"]["fields"]
        [mods] = [f for f in fields if f["path"] == "ops[].updateMods"]
        self.assertEqual(mods["typeLabel"], "document")
        self.assertEqual(mods["typeRule"], "bulk.pipeline")
        self.assertTrue(compatible(mods["effectiveType"], [{"$set": {"a": 1}}]))
        for bad in (1, True, "a", [1], [{}], [{"foo": 1}]):
            self.assertFalse(compatible(mods["effectiveType"], bad))

    def test_statement_paths(self):
        fields = contract.coverage(command="update")["update"]["fields"]
        paths = {f["path"]: f for f in fields}
        self.assertIn("updates[].sort", paths)
        self.assertNotIn("sort", paths)
        self.assertEqual(paths["updates[].q"]["typeLabel"], "document")
        self.assertGreater(paths["updates[].q"]["occurrences"], 0)
        self.assertEqual(paths["updates[].arrayFilters"]["status"], "witnessed")
        query = {"updates": [{"multi": False}, {"multi": True}, {"q": {}}]}
        self.assertEqual(values(query, "updates[].multi"), [False, True])

    def test_malformed_witness_rejected(self):
        plan = next(p for p in contract.compile_plans() if p.name == "query-window")
        step = plan.steps[1]
        bad = replace(step, request={**step.request, "limit": True})
        with self.assertRaisesRegex(ValueError, "find.limit"):
            ledger.options([replace(plan, steps=(bad,))])
        self.assertIsNone(compatible("undetermined", 1))

    def test_negative_types_require_one_cited_mismatch_and_a_rejection(self):
        plan = next(p for p in contract.compile_plans() if p.name == "query-window")
        s = plan.steps[1]
        bad = replace(s, request={**s.request, "limit": True}, invalid_type="limit", expect=fail())

        def audit(step):
            return ledger.options([replace(plan, steps=(step,))], "find")

        stats, records = audit(bad)
        field, = (item for item in records["find"]["fields"] if item["path"] == "limit")
        self.assertEqual(stats["invalidOccurrences"], 1)
        self.assertEqual((field["invalidOccurrences"], field["occurrences"], field["status"]), (1, 0, "open"))
        for invalid in (replace(bad, expect=ok()), replace(bad, invalid_type="sort"),
                        replace(bad, request={**s.request, "limit": 1}), replace(bad, invalid_type=""),
                        replace(bad, request=s.request, invalid_type="missing"),
                        replace(bad, request={**bad.request, "skip": False})):
            with self.assertRaises(ValueError):
                audit(invalid)

    def test_result_tables_do_not_add_command_options(self):
        stats, commands = ledger.options(contract.compile_plans("all"))
        self.assertEqual(sum(stats[k] for k in ("option", "argument", "variant", "result", "unresolved", "helper")),
                         contract.sources.summary()["fieldTableRows"])
        outputs = [f["path"] for f in commands["find"]["fields"] if f["role"] == "result"]
        self.assertEqual(outputs, ["cursor", "ok"])
        self.assertEqual(commands["getLastError"]["removed"], "5.1")
        with self.assertRaisesRegex(ValueError, "unknown command"):
            ledger.options([], "imaginary")

    def test_bound_placeholders_do_not_invent_new_field_names(self):
        stats, commands = ledger.options([])
        self.assertEqual(stats["unresolved"], 0)
        [parameter] = commands["getClusterParameter"]["fields"]
        self.assertEqual((parameter["role"], parameter["path"]), ("argument", "getClusterParameter"))
        for value in ("*", "one", ["x", "y"]):
            self.assertTrue(compatible(parameter["typeLabel"], value))
        self.assertFalse(compatible(parameter["typeLabel"], ["x", 3]))
        shard = commands["addShardToZone"]["fields"][0]
        self.assertEqual((shard["path"], shard["sourceCell"]), ("addShardToZone", "addShardtoZone"))
        self.assertTrue(shard["evidence"])
        metadata = {"comment": "check", "apiVersion": "1", "$db": "admin", "lsid": {}}
        self.assertEqual(values({"getParameter": "*", **metadata}, "<parameter>"), [])
        op = {"currentOp": 1, "$all": False, "$ownOps": True, **metadata}
        self.assertEqual(values(op, "<filter>"), [])
        self.assertEqual(values({**op, "active": True, "numYields": 0}, "<filter>"),
                         [{"active": True, "numYields": 0}])

    def test_argument_examples_are_variants_of_one_field(self):
        _, commands = ledger.options([], "usersInfo")
        rows = commands["usersInfo"]["fields"]
        variants = [r["form"] for r in rows if r["role"] == "variant"]
        self.assertEqual(sum(r["role"] == "argument" for r in rows), 1)
        qualified = {"user": "reader", "db": "work"}
        inputs = [1, "reader", qualified, [qualified], {"forAllDBs": True}]
        self.assertEqual([user_form(v) for v in inputs], variants)
        self.assertEqual(user_form(["one", "two"]), "list")
        for value in (None, True, {"forAllDBs": 1}, {"db": "work"}, ["one", qualified], []):
            self.assertIsNone(user_form(value))
