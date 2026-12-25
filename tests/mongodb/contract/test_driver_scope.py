from copy import deepcopy
import unittest

import contract
import driver_scope as scope
import sources


class DriverSources(unittest.TestCase):
    def test_tree(self):
        rows = sources.rows("driver_scope")
        paths = [r["source"] for r in rows]
        self.assertEqual(paths, sorted(p for p in sources.manifest()
                                       if p.startswith("drivers/") and p.endswith((".md", ".rst", ".txt"))))
        self.assertEqual(len(paths), 163)
        redirects = [r for r in rows if r["kind"] == "redirect"]
        self.assertEqual(len(redirects), 54)
        self.assertTrue(all(r["target"] in paths and r["target"].endswith(".md") for r in redirects))
        self.assertEqual([r["source"] for r in redirects if r["target"] != r["link"]], ["drivers/dbref.rst"])
        self.assertEqual([r["source"] for r in rows if r["kind"] == "deprecated"], ["drivers/driver-bulk-update.rst"])
        with self.assertRaisesRegex(ValueError, "tree"):
            scope.inventory({k: "" for k in paths[1:]}, sources.ORIGINS["drivers"])
        with self.assertRaisesRegex(ValueError, "tree"):
            scope.inventory({k: "" for k in paths}, dict(sources.ORIGINS["drivers"], revision="head"))

    def test_scan(self):
        doc = "\n".join(["## Prose Tests", "Drivers MUST NOT.", "### Case A", "SHOULD", "~~~text",
                         "MUST", "## ignored", "~~~", " ```", "MAY", " ```", "## Other",
                         "REQUIRED", "## Changelog", "MAY", "### Another change", "MUST", "## New", "OPTIONAL"])
        self.assertEqual(scope.scan(doc), {"prose": [[1, 11]], "modalLines": [2, 4, 13, 19]})

    def test_line_overlap_is_not_document_credit(self):
        path = "drivers/tests/README.md"
        source = [{"source": path, "kind": "tests", "modalLines": [1, 4, 6], "prose": [[1, 3], [4, 5]]}]
        before = deepcopy(source)
        rules = {"a": {"evidence": [f"{path}#L4-L5", f"{path}#L4", "drivers/other.md#L1-L3"]},
                 "b": {"evidence": [f"{path}#L5-L6"]}}
        row, = scope.summarize(source, rules)["files"]
        self.assertEqual(row["uncited"], [1])
        self.assertEqual(row["rules"], 2)
        self.assertEqual([s["rules"] for s in row["prose"]], [[], ["a", "b"]])
        self.assertEqual(before, source)

    def test_missing_citation_stays_visible(self):
        rows = sources.rows("driver_scope")
        self.assertEqual(sum(len(r.get("prose", [])) for r in rows), 32)
        rules = contract.rulebook()
        summary = scope.summarize(rows, rules)
        self.assertEqual(summary["documents"]["specification"], 55)
        self.assertEqual(sum(f["modalLines"] for f in summary["files"]), 3611)
        entry, = (r for r in summary["files"] if r["source"] == "drivers/retryable-reads/tests/README.md")
        self.assertIn("client.fault_retry_read_limit", entry["prose"][0]["rules"])
        self.assertIn("## Driver specification sources", list(scope.markdown(summary)))
