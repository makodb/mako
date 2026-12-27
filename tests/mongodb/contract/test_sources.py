"""Source and extraction checks that do not require a network or server."""

import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import contract
import sources


class SourceTests(unittest.TestCase):
    def test_chunk_splits_and_change_stream_fragments_have_distinct_sources(self):
        rules = contract.rulebook()
        stage = "manual/reference/operator/aggregation/changeStreamSplitLargeEvent.txt#"
        command = "manual/reference/command/split.txt#"
        for key in ("chunk.empty_bounds", "chunk.hash_median", "chunk.partition", "rmode.split",
                    "client.partition", "partition.map", "enlist.cut"):
            self.assertTrue(any(s.startswith(command) for s in rules[key]["evidence"]), key)
        self.assertTrue(all(s.startswith("manual/reference/command/moveRange.txt#")
                            for s in rules["migration.range"]["evidence"]))
        self.assertTrue(any(s.startswith(stage) for s in rules["split.placement"]["evidence"]))
        for key in ("chunk.median", "partition.map", "migration.range", "client.partition"):
            rule = rules[key]
            bad = {**rule, "evidence": [*rule["evidence"], stage + "L21-L24"]}
            with self.assertRaisesRegex(ValueError, "change stream stage"):
                contract.validate_rules(json.dumps([bad]), sources.rows("commands"), sources.manifest(), [])

    def test_release_evidence_is_declarative_or_test_only_and_version_pinned(self):
        sha = sources.digest(b"evidence")
        revision = sources.ORIGINS["release"]["revision"]
        for path in ("src/mongo/s/analyze_shard_key_cmd.idl", "jstests/core/example.js", "jstests/data/cases.json",
                     "src/mongo/db/pipeline/expression_test.cpp", "src/mongo/bson/bson_depth.h"):
            name = "release/" + path
            self.assertEqual(sources.parse_manifest(sha + "  " + name), {name: sha})
            with patch.object(sources, "obtain") as get:
                sources.fetch((name, sha), True)
                self.assertEqual(get.call_args.args[1], f"https://raw.githubusercontent.com/mongodb/mongo/{revision}/{path}")
            with patch.dict(sources.ORIGINS["release"], version="8.1.0"), self.assertRaisesRegex(ValueError, "release"):
                sources.fetch((name, sha), True)
        for path in ("src/mongo/command.cpp", "jstests/file.py", "jstests/../file.js", "src/mongo/.//a.idl",
                     "src/mongo2/file.idl", "src/mongo/command.js", "elsewhere/test.json",
                     "src/mongo/db/expression.cpp", "src/mongo/db/expression_test_helper.cpp",
                     "src/mongo/db/expression_test.cpp.old", "src/mongo/db/../expression_test.cpp",
                     "src/mongo/bson/bson_depth.cpp", "src/mongo/bson/other.h", "src/mongo/db/bson_depth.h"):
            with self.assertRaisesRegex(ValueError, "bad source"):
                sources.parse_manifest(sha + "  release/" + path)

    def test_wiki_is_restricted_to_the_pinned_test_command_document(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(sources, "CACHE", Path(tmp)):
            item = (sources.FAIL_COMMAND, sources.digest(b"page"))
            with patch.object(sources.subprocess, "check_output", side_effect=[b"", b"", b"page"]) as git:
                with self.assertRaises(ValueError):
                    sources.fetch(item, True)
                self.assertEqual(sources.fetch(item, False), "page")
                self.assertIn(sources.ORIGINS["wiki"]["revision"], git.call_args_list[1].args[0])
                self.assertEqual(sources.fetch(item, True), "page")
                self.assertEqual(git.call_count, 3)
            with self.assertRaises(ValueError):
                sources.parse_manifest(item[1] + "  wiki/other.md")
            with patch.object(sources.subprocess, "check_output", return_value=b"wrong"):
                with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                    sources.fetch((sources.FAIL_COMMAND, sources.digest(b"different")), False)
            self.assertEqual(sources.fetch(item, True), "page")

    def test_offline_cache_uses_content_and_never_shares_mutable_results(self):
        path = "manual/reference/command/ping.txt"
        from mongo80.idl_callbacks import CALLBACKS
        from mongo80.idl_shapes import PARSERS
        serializer = next(iter(PARSERS.values()))
        constraint = next(iter(CALLBACKS.values()))
        with tempfile.TemporaryDirectory() as tmp, patch.object(sources, "SPEC", Path(tmp)), \
                patch.dict(PARSERS, {}, clear=True), \
                patch.dict(CALLBACKS, {}, clear=True), \
                patch.dict(contract.ledger.fields.ROW_REVIEWS, {}, clear=True):
            root = Path(tmp)
            (root / "inventory").mkdir()
            lock = root / "sources.sha256"
            rules = root / "rules.json"
            commands = root / "inventory/commands.jsonl"
            bounds = root / "inventory/source_lines.jsonl"
            lock.write_text("0" * 64 + "  " + path + "\n")
            rules.write_text(json.dumps([{"id": "demo.rule", "layer": "server", "obligation": "Reply.",
                                          "commands": ["ping"], "evidence": [path + "#L2"]}]))
            commands.write_text(json.dumps({"command": "ping", "removed": None}))
            bounds.write_text(json.dumps({"source": path, "lines": 2}))
            contract.rulebook()["demo.rule"]["commands"].clear()
            with patch.dict(PARSERS, {"extra": serializer}), self.assertRaisesRegex(ValueError, "source bounds"):
                contract.rulebook()
            with patch.dict(CALLBACKS, {"extra": constraint}), self.assertRaisesRegex(ValueError, "source bounds"):
                contract.rulebook()
            self.assertEqual(contract.rulebook()["demo.rule"]["commands"], ["ping"])
            for file, before, after in ((bounds, "2", "1"), (commands, "ping", "pong"),
                                        (lock, "ping", "pong"), (rules, "#L2", "#L3")):
                data = file.read_text()
                file.write_text(data.replace(before, after))
                with self.assertRaises(ValueError):
                    contract.rulebook()
                file.write_text(data)
                contract.rulebook()
            with self.assertRaisesRegex(ValueError, "source lines missing"):
                contract.rulebook({path: "only one line"}, root)
            contract.ledger.fields.ROW_REVIEWS[("ping", 2, 2, None)] = ("option", "value", None, "L3")
            with self.assertRaisesRegex(ValueError, "source lines missing"):
                contract.rulebook()

    def test_schema_inventory_distinguishes_omissions_and_extensions(self):
        rows = sources.rows("schema")
        omitted = {r["keyword"] for r in rows if r.get("omitted")}
        self.assertEqual(omitted, {"$ref", "$schema", "default", "definitions", "format", "id"})
        supported = {r["keyword"] for r in rows if not r.get("omitted")}
        self.assertEqual(len(supported), 29)
        self.assertIn("bsonType", supported)
        self.assertFalse(omitted & supported)
        self.assertEqual(len(rows), len(supported) + len(omitted))
        self.assertTrue(all(r["line"] > 0 for r in rows))
        with self.assertRaisesRegex(ValueError, "draft reference"):
            list(sources.schema_rows({"manual/reference/operator/query/jsonSchema.txt": "",
                                     "manual/includes/schema-validation/json-schema-intro.rst": "",
                                     sources.VALIDATION: ""}))

    def test_manual_examples_require_the_versioned_link_and_include(self):
        path = "code-examples/tested/sample.js"
        docs = {"manual/code-examples/tested": "../../../../code-examples/tested",
                "examples/" + path: "example", "manual/x.txt": f"  .. input:: /{path}"}
        sources.check_manual_examples(docs)
        with self.assertRaisesRegex(ValueError, "example link"):
            sources.check_manual_examples({**docs, "manual/code-examples/tested": "elsewhere"})
        with self.assertRaisesRegex(ValueError, "no longer includes"):
            sources.check_manual_examples({**docs, "manual/x.txt": "no example"})

    def test_inventory(self):
        stats = sources.summary()
        self.assertEqual(stats["commandPages"], len(set(
            entry["command"] for entry in sources.rows("commands"))))
        self.assertEqual(stats["removed"], ["getLastError", "shardConnPoolStats", "unsetSharding"])
        self.assertEqual(sources.rows("versions"),
                         [{"server": "8.0", "libmongoc": "2.6.1", "wire": 25}])

    def test_storage_depth_limits_match_pinned_parameter_and_constants(self):
        from mongo80 import boundaries
        row, = sources.rows("depth_parameter")
        self.assertEqual(row, {"parameter": "maxBSONDepth", "setAt": "startup",
                               "default": boundaries.DEFAULT_DEPTH, "reserve": boundaries.RESERVED,
                               "minimum": boundaries.DEPTH_CONTROLS["depth-minimum"], "maximum": 250})
        self.assertEqual(row["minimum"] - row["reserve"], 1)
        self.assertEqual(boundaries.DEPTH_CONTROLS["depth-hundred"] - row["reserve"], 100)

    def test_versioned_method_and_command_names_are_distinct(self):
        api = sources.rows("stable")
        by_role = {(e["role"], e["symbol"]): e for e in api}
        self.assertIn(("dbcommand", "getMore"), by_role)
        self.assertNotIn(("dbcommand", "bulkWrite"), by_role)
        self.assertTrue(by_role[("method", "db.collection.bulkWrite()")]["v1"])
        self.assertFalse(by_role[("pipeline", "$listLocalSessions")]["v1"])
        self.assertIn("limitations", by_role[("dbcommand", "find")]["note"])

    def test_expression_accumulator_and_window_are_separate_sources(self):
        declared = {(role, name): sources.operator_path(row["page"])
                    for row in sources.rows("operators") for role, name, _ in row["declarations"]}
        self.assertEqual(declared["expression", "$sum"], "manual/reference/expression/sum.txt")
        self.assertEqual(declared["group", "$sum"], "manual/reference/operator/aggregation/sum.txt")
        self.assertEqual(declared["window", "$sum"], "manual/reference/mql/window-functions/sum.txt")
        self.assertEqual(declared["expression", "$concatArrays"], "manual/reference/expression/concatArrays.txt")
        self.assertEqual(len([1 for role, _ in declared if role == "window"]), 32)
        with self.assertRaisesRegex(ValueError, "duplicate operator"):
            list(sources.operator_rows({"manual/reference/expression/a.txt": ".. expression:: $sum",
                                        "manual/reference/expression/b.txt": ".. expression:: $sum"}))

    def test_typed_index_cross_check_keeps_unresolved_roles(self):
        rows = {(r["role"], r["symbol"]): r for r in sources.rows("references")}
        self.assertEqual(rows["update", "$"]["page"], "update/positional.txt")
        self.assertEqual(rows["update", "$[<identifier>]"]["page"], "update/positional-filtered.txt")
        self.assertIsNone(rows["pipeline", "$vectorSearch"]["page"])
        stats = sources.summary()
        self.assertIn("expression $vectorSearch", stats["declarationsWithoutReference"])
        self.assertIn("pipeline $vectorSearch", stats["referencesWithoutDeclaration"])
        self.assertIn("aggregation/search.txt", stats["operatorPagesWithoutDeclaration"])
        for key, row in rows.items():
            if key[0] == "window":
                self.assertIsNotNone(row["page"])
        self.assertEqual(stats["operatorReferences"] - len(stats["referencesWithoutDeclaration"]),
                         stats["operatorDeclarations"] - len(stats["declarationsWithoutReference"]))

    def test_command_notices_keep_cross_references_and_scope(self):
        notices = {row["command"]: row["notices"] for row in sources.rows("commands") if row.get("notices")}
        self.assertEqual({name for name, labels in notices.items() if "internal" in labels},
                         {"applyOps", "whatsmyuri", "lockInfo", "moveChunk", "unsetSharding"})
        self.assertEqual(notices["moveChunk"]["internal"], ["manual/reference/command/moveChunk.txt#L21"])
        self.assertEqual({name for name, labels in notices.items() if "Atlas only" in labels},
                         {"createSearchIndexes", "dropSearchIndex", "updateSearchIndex"})
        locked = sources.manifest()
        for name, labels in notices.items():
            for refs in labels.values():
                self.assertTrue(refs[0].startswith("manual/reference/command/" + name + ".txt#L"))
                for ref in refs:
                    path, line = ref.split("#L")
                    self.assertIn(path, locked)
                    self.assertGreater(int(line), 0)
        self.assertEqual(len(notices["mapReduce"]["deprecated 5.0"]), 2)
        self.assertEqual(len(notices["createSearchIndexes"]["Atlas only"]), 2)
        self.assertNotIn("hello", notices)
        self.assertNotIn("serverStatus", notices)

    def test_internal_administrative_label_must_belong_to_the_declaration(self):
        path = "manual/reference/command/a.txt"
        label = "   Internal administrative command. More text."
        for start in ("", ".. dbcommand:: b\n", ".. dbcommand:: a\n\n   Example:\n"):
            self.assertNotIn("internal", sources.command_notices({path: start + label}, path))
        first = ".. dbcommand:: a\n\n" + label
        self.assertEqual(sources.command_notices({path: first}, path), {"internal": [path + "#L3"]})

    def test_missing_or_changed_included_notice_fails_extraction(self):
        path = "manual/reference/command/test.txt"
        docs = {path: ".. include:: /includes/deprecated-get-set-auditconfig.rst"}
        with self.assertRaisesRegex(ValueError, "unlocked command notice"):
            sources.command_notices(docs, path)
        docs["manual/includes/deprecated-get-set-auditconfig.rst"] = "changed"
        with self.assertRaisesRegex(ValueError, "missing command notice"):
            sources.command_notices(docs, path)

    def test_operator_notices_preserve_explicit_scope_only(self):
        notices = sources.summary()["operatorNotices"]
        self.assertEqual({page for page, info in notices.items() if "Atlas only" in info},
                         {"aggregation/listSearchIndexes.txt", "aggregation/searchMeta.txt",
                          "aggregation/vectorSearch.txt"})
        self.assertIn("Atlas Search index", notices["aggregation/search.txt"])
        self.assertIn("command index", notices["aggregation/interface.txt"])
        self.assertIn("Atlas procedure", notices["aggregation/queryStats/toggle-logging.txt"])
        directive, policy = notices["aggregation/queryStats/toggle-logging.txt"]["Atlas logging policy"]
        self.assertTrue(directive.endswith("toggle-logging.txt#L20"))
        self.assertTrue(policy.endswith("logging-intro.rst#L1"))
        self.assertIn("mongos only", notices["aggregation/shardedDataDistribution.txt"])
        self.assertNotIn("aggregation/merge.txt", notices)
        self.assertNotIn("aggregation/rankFusion.txt", notices)
        for page in ("aggregation/function.txt", "aggregation/accumulator.txt", "query/where.txt"):
            directive, source = notices[page]["deprecated 8.0"]
            self.assertTrue(directive.startswith(sources.operator_path(page) + "#L"))
            self.assertEqual(source, "manual/includes/server-side-js-deprecated.rst#L1")
        self.assertIn("deprecated 3.4", notices["aggregation/substr.txt"])

    def test_operator_notice_rejects_irrelevant_or_unlocked_includes(self):
        key = sources.operator_path("aggregation/interface.txt")
        with self.assertRaisesRegex(ValueError, "review aggregation command index"):
            sources.operator_notices({key: "Aggregation Database Commands and Methods"}, key)
        path = sources.operator_path("aggregation/function.txt")
        docs = {path: ".. include:: /includes/server-side-js-deprecated.rst"}
        with self.assertRaisesRegex(ValueError, "missing operator notice"):
            sources.operator_notices(docs, path)
        docs["manual/includes/server-side-js-deprecated.rst"] = (
            "Starting in MongoDB 8.0, server-side JavaScript functions\n(:query:`$where`) are\ndeprecated.")
        with self.assertRaisesRegex(ValueError, "missing operator notice"):
            sources.operator_notices(docs, path)
        docs[path] = ".. expression:: $function\n\n   Option\n   .. deprecated:: 8.0"
        self.assertEqual(sources.operator_notices(docs, path), {})

    def test_includes_and_unlisted_pages(self):
        commands = {row["command"]: row for row in sources.rows("commands")}
        self.assertEqual(commands["commitTransaction"]["index"], "Session Commands")
        self.assertEqual(commands["createSearchIndexes"]["index"], "Atlas Search")
        self.assertIsNone(commands["getMore"]["index"])
        self.assertIn("batchSize", commands["getMore"]["tables"][0]["rows"].values())

    def test_tables_preserve_unclassified_rows_and_result_boundary(self):
        page = ("   * - Field\n   * - .. _link:\n\n       \x60\x60q\x60\x60\n"
                "   * - <placeholder>\nOutput\n   * - Field\n   * - ok\n")
        self.assertEqual(sources.field_tables(page),
                         [{"line": 1, "rows": {"2": "q", "5": None}},
                          {"line": 7, "rows": {"8": "ok"}}])

    def test_driver_mapping(self):
        exports = {name for h in sources.rows("client") for name in h["exports"]}
        self.assertTrue({"mongoc_collection_insert_one", "mongoc_collection_find_with_opts",
                         "mongoc_cursor_next", "mongoc_client_command_simple"} <= exports)
        parsers = {p["parser"]: p["recognizedKeys"] for p in sources.rows("options")}
        self.assertIn("ordered", parsers["insert_many"])
        self.assertNotIn("ordered", parsers["insert_one"])
        self.assertIn("insertOne", {name for suite in sources.rows("suites")
                                    for name in suite["operations"]})

    def test_cache_integrity(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "cache"
            sha = sources.digest(b"upstream")
            path.write_bytes(b"upstream")
            self.assertEqual(sources.obtain(path, "", sha, True), path)
            path.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "corrupt source"):
                sources.obtain(path, "", sha, True)
