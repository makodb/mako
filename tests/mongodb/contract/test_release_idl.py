from collections import Counter
from types import SimpleNamespace
import unittest

import contract
import declaration_coverage as coverage
import release_idl as idl
import sources
from mongo80.terms import fail, ok


class Declarations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        inventory = sources.rows("declarations")
        cls.commands = {r["command"]: r for r in inventory if "command" in r}
        cls.types = {r["symbol"]: r for r in inventory if "command" not in r}

    def test_all_pages_and_only_explicit_request_or_reply_names(self):
        self.assertEqual(set(self.commands), {r["command"] for r in sources.rows("commands")})
        self.assertEqual(Counter(r["kind"] for r in self.commands.values()),
                         {"commands": 103, "request": 5, "options": 1, "manual": 49, "removed": 3})
        self.assertEqual(self.commands["getParameter"]["symbol"], "GetParameterOptions")
        self.assertEqual(self.commands["killSessions"]["symbol"], "KillSessionsCmdFromClient")
        self.assertEqual(self.commands["analyzeShardKey"]["reply"], "analyzeShardKeyResponse")
        self.assertNotIn("reply", self.commands["mergeAllChunksOnShard"])
        self.assertEqual(self.commands["bulkWrite"]["apiVersion"], "1")
        self.assertEqual(self.commands["dropIndexes"]["alias"], "deleteIndexes")
        self.assertEqual(self.commands["applyOps"]["kind"], "request")
        self.assertEqual(self.commands["serverStatus"]["kind"], "manual")
        self.assertEqual(self.commands["getLastError"]["kind"], "removed")

    def test_lines_and_references_are_closed(self):
        limits = {r["source"]: r["lines"] for r in sources.rows("source_lines")}
        manifest = sources.manifest()
        for row in (*self.commands.values(), *self.types.values()):
            if "source" not in row:
                continue
            self.assertTrue(row["source"].startswith("release/src/mongo/"))
            for record in (row, *row.get("fields", ())):
                contract.check_evidence(f'{row["source"]}#L{record["line"]}', manifest, limits=limits)
            if "reply" in row:
                self.assertIn(row["reply"], self.types)
            for field in row.get("fields", ()):
                for ref, _ in idl.leaves(field["type"]):
                    self.assertIn(ref, self.types)
            for link in row.get("chains", ()):
                self.assertEqual(self.types[link]["kind"], "structs")

    def test_string_enums_are_not_yaml_flags_and_arrays_retain_variants(self):
        self.assertIn("off", self.types["ValidationLevel"]["values"])
        self.assertEqual(self.types["uuid"]["bindata_subtype"], "uuid")
        self.assertTrue(idl.flag("true"))
        with self.assertRaises(ValueError):
            idl.flag("yes")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            idl.parse("fields:\n  limit: int\n  limit: long\n")
        expr = idl.type_expr("array<variant<One, array<Two>, Three>>")
        self.assertEqual(list(idl.leaves(expr)), [("One", "[]"), ("Two", "[][]"), ("Three", "[]")])
        self.assertEqual(idl.type_expr({"variant": ["bool", "object"]}), idl.type_expr("variant<bool, object>"))
        for invalid in ("a>", "variant<>", "array<>", "variant<int,>", {"unexpected": 1}):
            with self.assertRaises(ValueError):
                idl.type_expr(invalid)

    def test_chains_structured_arguments_and_public_field_paths(self):
        def paths(command):
            return dict(coverage.declarations(self.commands[command], self.types))
        self.assertTrue(paths("insert")["documents"]["supports_doc_sequence"])
        self.assertEqual(paths("insert")["ordered"]["symbol"], "WriteCommandRequestBase")
        self.assertEqual(paths("insert")["ordered"]["default"], "true")
        self.assertIn("getParameter.showDetails", paths("getParameter"))
        self.assertIn("killSessions[].id", paths("killSessions"))
        self.assertNotIn("killSessions", paths("killSessions"))
        self.assertIn("key", paths("shardCollection"))
        self.assertIn("ops[].updateMods", paths("bulkWrite"))
        self.assertNotIn("keyCharacteristics.numDocsTotal", paths("analyzeShardKey"))
        self.assertEqual(paths("analyzeShardKey")["sampleRate"]["validator"], {"gt": "0", "lte": "1"})

    def test_coverage_distinguishes_rejection_success_and_absence(self):
        paths = ((p, {"privatePath": False}) for p in ("a[].x", "b", "missing"))
        requests = [(SimpleNamespace(request={"a": [{"x": 1}, {"x": 2}], "b": None}, expect=fail(2)), "bad"),
                    (SimpleNamespace(request={"a": [{"x": 3}]}, expect=ok()), "good")]
        a, b, missing = coverage.inputs(paths, requests, {"b"})
        self.assertEqual(a["outcomes"], {"error": 1, "ok": 1})
        self.assertEqual(a["example"], "good")
        self.assertEqual(b["example"], "bad")
        self.assertEqual(b["status"], "other")
        self.assertTrue(b["manualInput"])
        self.assertEqual(missing["status"], "absent")
        self.assertNotIn("example", missing)
        self.assertFalse(coverage.present({"a": {"x": 1}}, "a[].x"))

    def test_raw_and_helper_key_paths_stay_separate(self):
        result = contract.coverage(command="analyzeShardKey")["analyzeShardKey"]
        inputs = {r["path"]: r for r in result["release"]["inputs"]}
        self.assertEqual(inputs["key"]["occurrences"], result["rawOperations"])
        self.assertEqual(inputs["key"]["status"], "success")
        self.assertNotIn("shardKey", inputs)
        self.assertFalse(inputs["key"]["manualInput"])
        self.assertEqual(inputs["$readPreference"]["example"]["history"], "analyze_wire_primary")
