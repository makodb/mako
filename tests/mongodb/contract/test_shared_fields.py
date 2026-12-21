from unittest.mock import patch
import unittest

import contract
import ledger
from mongo80 import fields
import sources


class SharedFieldTests(unittest.TestCase):
    def test_extraction_retains_both_source_positions(self):
        docs = {"manual/includes/test.rst": ".. list-table::\n\n   * - Field Name\n     - Value\n   * - address"}
        [table] = sources.command_tables("Parameters\n.. include:: /includes/test.rst", docs)
        self.assertEqual(table, {"line": 3, "rows": {"5": "address"}, "source": "manual/includes/test.rst",
                                 "includeLine": 2})
        with self.assertRaisesRegex(ValueError, "unreviewed included"):
            fields.included(("other", 2, table["source"], 3), 5, "address")
        with patch.dict(fields.INCLUDED, {}, clear=True), self.assertRaisesRegex(ValueError, "unreviewed included"):
            ledger.options([])

    def test_helper_and_results_do_not_become_command_inputs(self):
        entries = contract.coverage(command="analyzeShardKey")["analyzeShardKey"]["fields"]
        self.assertEqual([e["path"] for e in entries if e["role"] == "helper"],
                         ["shardKey", "keyCharacteristics", "readWriteDistribution", "sampleRate", "sampleSize"])
        self.assertFalse(any(e["role"] == "option" for e in entries))
        outputs = {e["path"]: e for e in entries if e["role"] == "result"}
        self.assertEqual(len(outputs), 31)
        for path in ("keyCharacteristics.mostCommonValues[].frequency",
                     "keyCharacteristics.monotonicity.recordIdCorrelationCoefficient",
                     "readDistribution.sampleSize.total", "writeDistribution.sampleSize.total"):
            self.assertIn(path, outputs)
        self.assertEqual(outputs["keyCharacteristics.monotonicity.type"]["sourceCell"], "monotoncity.type")

    def test_every_shared_row_has_checked_provenance(self):
        _, commands = ledger.options([])
        bounds = {r["source"]: r["lines"] for r in sources.rows("source_lines")}
        manifest = sources.manifest()
        for name, cmd in commands.items():
            for row in cmd["fields"]:
                if "source" in row:
                    self.assertTrue(row["evidence"][0].startswith("manual/reference/command/" + name + ".txt#"))
                    self.assertTrue(row["evidence"][1].startswith(row["source"] + "#"))
                    for ref in row["evidence"]:
                        contract.check_evidence(ref, manifest, limits=bounds)
        for name, prefix in (("createSearchIndexes", "indexes[].definition."), ("updateSearchIndex", "definition.")):
            self.assertIn(prefix + "mappings.dynamic", [r["path"] for r in commands[name]["fields"]])
        for name in ("createRole", "createUser", "updateRole", "updateUser"):
            for field in ("clientSource", "serverAddress"):
                [row] = [f for f in commands[name]["fields"] if f["path"] == "authenticationRestrictions[]." + field]
                self.assertFalse(fields.compatible(row["effectiveType"], [42]))
                self.assertTrue(fields.compatible(row["effectiveType"], ["127.0.0.1"]))
