from collections import Counter
from types import SimpleNamespace
import unittest

import contract
import offline_checks
import declaration_coverage as coverage
import release_idl as idl
import sources
from mongo80.terms import Bag, Contains, Elements, IfPresent, Kind, Number, OneOf, fail, ok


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

    def test_reply_paths_distinguish_alternatives_required_members_and_optional_arrays(self):
        seg = ("cursor", "firstBatch", "[]", "value")
        p = lambda x: ok(cursor=Contains({"firstBatch": x}))
        row = Contains({"value": 1})
        for data in ([row], Bag([row]), Elements(row, 1), Elements(row, first=row),
                     Elements(Contains({}), some=row)):
            self.assertEqual(coverage.mention(p(data), seg), "required")
        for data in ([], [Contains({})], [Kind.DOCUMENT], {"value": 1}):
            self.assertIsNone(coverage.mention(p(data), seg))
        for data in ([IfPresent(row)], IfPresent([row]), [Contains({"value": IfPresent(1)})], Elements(row)):
            self.assertEqual(coverage.mention(p(data), seg), "conditional")
        self.assertEqual(coverage.mention(OneOf((p([row]), p([]))), seg), "conditional")
        self.assertEqual(coverage.mention(OneOf((p([row]), p([{"value": 2}]))), seg), "required")

    def test_positive_reply_credit_is_explicit_and_successful(self):
        path = [(name, {"privatePath": False}) for name in ("a", "b", "c", "code", "missing")]
        observations = [(SimpleNamespace(expect=fail(2)), "error"),
                        (SimpleNamespace(expect=Contains({"ok": Number(1), "a": None, "b": IfPresent(1)},
                                                         ("c",))), "positive")]
        rows = list(coverage.replies(path, observations))
        self.assertEqual([row["status"] for row in rows],
                         ["required", "conditional", "forbidden", "other", "unmentioned"])
        self.assertEqual(rows[0]["example"], "positive")
        self.assertEqual(rows[3]["example"], "error")
        self.assertNotIn("example", rows[-1])

    def test_operating_mode_cannot_witness_participant_metadata(self):
        hello = SimpleNamespace(command="hello", expect=ok(readOnly=False))
        paths = [("readOnly", {"privatePath": True})]
        reply, = coverage.replies(paths, [(hello, "greeting")])
        generic, = coverage.replies(paths, [(hello, "greeting")], generic=True)
        self.assertEqual((reply["status"], generic["status"]), ("required", "unmentioned"))

    def test_parent_omission_is_never_a_child_observation(self):
        paths = [(name, {"privatePath": False}) for name in ("cursors[].cursor.id", "cursors", "cursors[].cursor")]
        ordinary = SimpleNamespace(expect=Contains({"ok": Number(1)}, ("cursors",)))
        parent, nested, identifier = coverage.replies(paths, [(ordinary, "ordinary")])
        self.assertEqual(parent["status"], "forbidden")
        for child in (nested, identifier):
            self.assertEqual(child["status"], "excluded")
            self.assertEqual(child["excludedBy"], {"path": "cursors", "example": "ordinary"})
            self.assertEqual(child["occurrences"], 0)
            self.assertEqual(child["observations"], {})
            self.assertNotIn("example", child)
        mixed = [(ordinary, "ordinary"), (SimpleNamespace(expect=ok(cursors=[])), "empty")]
        self.assertEqual([r["status"] for r in coverage.replies(paths, mixed)],
                         ["required", "unmentioned", "unmentioned"])

    def test_release_reply_crosswalk_keeps_unbound_and_empty_replies_explicit(self):
        name = contract.coverage(command="find")["find"]["release"]
        self.assertEqual(name, offline_checks.planned("fields", "find", "release"))
        reply = {r["path"]: r for r in name["replies"]}
        self.assertEqual(reply["cursor.ns"]["status"], "required")
        self.assertEqual(reply["cursor.postBatchResumeToken"]["status"], "required")
        self.assertIn("step", reply["cursor.firstBatch"]["example"])
        self.assertNotIn("filter", reply)
        for cmd in ("count", "serverStatus"):
            self.assertEqual(offline_checks.planned("fields", cmd, "release", "replies"), [])

    def test_every_command_input_has_at_least_one_literal_request(self):
        summary = offline_checks.planned("declarations", "inputs")
        self.assertEqual(summary["absent"], 0)
        self.assertEqual(summary["success"] + summary["other"], 688)
        self.assertEqual(summary["other"], 14)
        self.assertEqual(summary["testCommandsOnly"], 4)

    def test_non_success_inputs_require_a_specific_rejection_or_process_exit(self):
        summary = offline_checks.planned("declarations")
        self.assertEqual(summary["inputDispositions"], {
            "clean-exit": 2, "parent-required": 6, "internal-create": 1, "retired-cache": 1,
            "transaction-metadata": 3, "removed": 1})
        self.assertEqual(summary["generic"], {"success": 60, "absent": 0, "other": 0})
        for name in ("shutdown", "create", "applyOps", "reshardCollection"):
            paths = offline_checks.planned("fields", name, "release", "inputs")
            for item in paths:
                if item["status"] == "other":
                    self.assertIn(item["rule"], contract.rulebook())
                    self.assertEqual(set(item["outcomes"]), {"exit", "error"} if name == "shutdown" else {"error"})
                    if name == "shutdown":
                        self.assertEqual(item["rule"], "stop.options")
                    if item["path"] == "temp":
                        from mongo80 import catalog_declarations
                        witness = item["example"]
                        plan, = (h for h in catalog_declarations.histories() if h.name == witness["history"])
                        step = plan.steps[witness["step"] - 1]
                        self.assertIs(type(step.request["temp"]), bool)
                        self.assertIn(item["rule"], step.rules)
                        self.assertEqual(step.expect.fields["ok"], Number(0))
                if name == "reshardCollection":
                    self.assertEqual(bool(item.get("testCommandsOnly")), item["path"].startswith("_preset"))

    def test_unreviewed_and_malformed_only_examples_do_not_close_a_path(self):
        fields = [{"path": "unexpected", "status": "other"}]
        with self.assertRaisesRegex(ValueError, "review release inputs"):
            coverage.dispositions("find", fields, [])
        fields = [{"path": p, "status": "other", "outcomes": {"error": 1}}
                  for p in ("temp", "encryptedFields.eccCollection")]
        with self.assertRaisesRegex(ValueError, "both Boolean"):
            coverage.dispositions("create", fields, [])

    def test_internal_sample_does_not_mark_the_router_connection(self):
        inputs = offline_checks.planned("fields", "find", "release", "inputs")
        fields = {r["path"]: r for r in inputs}
        self.assertTrue(fields["sampleId"]["internalHandshakeOnly"])
        self.assertEqual(fields["sampleId"]["example"]["profile"], "router")
        self.assertNotIn("internalHandshakeOnly", fields["filter"])

    def test_raw_and_helper_key_paths_stay_separate(self):
        result = offline_checks.planned("fields", "analyzeShardKey")
        inputs = {r["path"]: r for r in result["release"]["inputs"]}
        self.assertEqual(inputs["key"]["occurrences"], result["rawOperations"])
        self.assertEqual(inputs["key"]["status"], "success")
        self.assertNotIn("shardKey", inputs)
        self.assertFalse(inputs["key"]["manualInput"])
        preference = inputs["$readPreference"]
        self.assertEqual(preference["example"]["history"], "typed_query_primary")
        self.assertEqual(preference["example"]["step"], 4)
        rejected, = preference["domain"]["rejectionSites"]
        self.assertEqual((rejected["history"], rejected["step"]), ("typed_query_primary", 3))
