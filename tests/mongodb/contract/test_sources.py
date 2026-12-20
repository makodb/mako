"""Source and extraction checks that do not require a network or server."""

from pathlib import Path
import tempfile
import unittest

import sources


class SourceTests(unittest.TestCase):
    def test_inventory(self):
        stats = sources.summary()
        self.assertEqual(stats["commandPages"], len(set(
            entry["command"] for entry in sources.rows("commands"))))
        self.assertEqual(stats["removed"], ["getLastError", "shardConnPoolStats", "unsetSharding"])
        self.assertEqual(sources.rows("versions"),
                         [{"server": "8.0", "libmongoc": "2.6.1", "wire": 25}])

    def test_versioned_method_and_command_names_are_distinct(self):
        api = sources.rows("stable")
        by_role = {(e["role"], e["symbol"]): e for e in api}
        self.assertIn(("dbcommand", "getMore"), by_role)
        self.assertNotIn(("dbcommand", "bulkWrite"), by_role)
        self.assertTrue(by_role[("method", "db.collection.bulkWrite()")]["v1"])
        self.assertFalse(by_role[("pipeline", "$listLocalSessions")]["v1"])
        self.assertIn("limitations", by_role[("dbcommand", "find")]["note"])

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
