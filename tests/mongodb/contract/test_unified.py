import json
import unittest

import sources
import runner_skips
import unified


def gate(*clauses):
    return {"runOnRequirements": list(clauses)}


class UnifiedInventoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.suites = sources.rows("suites")
        cls.rows = sources.rows("unified")

    def test_static_c_exclusions_do_not_change_declared_requirements(self):
        entries = sources.rows("runner_skips")
        summary = runner_skips.summarize(self.rows, entries)
        self.assertEqual(summary["selectors"], 69)
        self.assertEqual((summary["file"], summary["case"]), (29, 40))
        self.assertEqual((summary["unmatched"], summary["duplicates"]), (3, 2))
        self.assertEqual((summary["cases"], summary["candidate"], summary["conditional"],
                          summary["other-version"]), (98, 81, 15, 2))
        self.assertGreaterEqual(summary["linked"], 5)
        example, = unified.lookup("sessions/unified/snapshot-sessions.json#1", self.rows, sources.C_DRIVER)
        self.assertEqual(example["gate"], "candidate")
        self.assertEqual(example["runnerSkipLine"], 62)
        self.assertTrue(example["runnerSkipSource"].endswith("/tests/unified/runner.c#L62"))
        self.assertEqual(example["history"], "driver-snapshot_program_1")

    def test_exclusions_reject_partial_file_and_fabricated_duplicate(self):
        entries = sources.rows("runner_skips")
        file = next(r for r in entries if r["scope"] == "file" and r["cases"] >= 2)
        rows = [dict(r) for r in self.rows]
        row = next(r for r in rows if r.get("runnerSkipLine") == file["line"])
        del row["runnerSkipLine"]
        updated = [{**r, "cases": r["cases"] - 1} if r == file else r for r in entries]
        with self.assertRaisesRegex(ValueError, "whole-file"):
            runner_skips.summarize(rows, updated)
        revised = [{**r, "duplicateOf": r["line"]} if "duplicateOf" in r else r for r in entries]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            runner_skips.summarize(self.rows, revised)
        for invalid in ('{"file", OTHER_MACRO},', '{"file"},', 'bad'):
            with self.assertRaisesRegex(ValueError, "unrecognized"):
                runner_skips.parse("\n".join([runner_skips.START, invalid, "{0},", "};"]))

    def test_case_index_reconciles_nested_operations_and_audited_assertions(self):
        summary = unified.summarize(self.suites, self.rows)["total"]
        self.assertEqual(summary["total"], 1629)
        self.assertEqual(summary["operations"], 3890)
        self.assertEqual(sum(summary[k] for k in ("candidate", "conditional", "skip", "other-version")), 1629)
        checked = {(r["suite"], r["testIndex"]): r["checked"] for r in self.rows if "checked" in r}
        self.assertEqual(checked, {(unified.example_path(r["suite"]), r["testIndex"]): r["assertions"]
                                   for r in sources.rows("examples") if r["status"] == "checked"})
        self.assertEqual(len(checked), summary["checked"])
        exceptions = [r for r in self.rows if "checked" in r and r["gate"] != "candidate"]
        import published_auth_retries as retries
        recovered = [r for r in exceptions if r["suite"] in retries.SUITES]
        self.assertEqual(len(recovered), 52)
        for row in recovered:
            self.assertEqual(row["history"], retries.linked(row).name)
        exceptions = [r for r in exceptions if r not in recovered]
        import published_auth_monitor as monitor
        monitored = [r for r in exceptions if monitor.selected(r)]
        self.assertEqual(len(monitored), 7)
        for row in monitored:
            self.assertEqual(row["history"], monitor.linked(row).name)
        exceptions = [r for r in exceptions if r not in monitored]
        import published_balance
        balanced = [r for r in exceptions if r["suite"] in published_balance.FILES]
        self.assertEqual(len(balanced), 36)
        for row in balanced:
            self.assertEqual(row["history"], published_balance.linked(row).name)
        exceptions = [r for r in exceptions if r not in balanced]
        import published_balanced_logs as logs
        logged = [r for r in exceptions if logs.selected(r)]
        self.assertEqual(len(logged), 4)
        for row in logged:
            self.assertEqual(row["history"], logs.linked(row).name)
        exceptions = [r for r in exceptions if r not in logged]
        import published_vault
        vault = [r for r in exceptions if r["suite"] in published_vault.FILES]
        self.assertEqual(len(vault), 21)
        for row in vault:
            self.assertEqual(row["history"], published_vault.linked(row))
        exceptions = [r for r in exceptions if r not in vault]
        import published_explicit
        local = [r for r in exceptions if published_explicit.selected(r)]
        self.assertEqual(len(local), 10)
        for row in local:
            self.assertEqual(row["history"], published_explicit.linked(row))
        exceptions = [r for r in exceptions if r not in local]
        import published_vault_writes
        writes = [r for r in exceptions if published_vault_writes.selected(r)]
        self.assertEqual(len(writes), 7)
        for row in writes:
            self.assertEqual(row["history"], published_vault_writes.linked(row))
        exceptions = [r for r in exceptions if r not in writes]
        import published_oidc
        machine = [r for r in exceptions if published_oidc.selected(r)]
        self.assertEqual(len(machine), 6)
        for row in machine:
            self.assertEqual(row["history"], published_oidc.linked(row).name)
        exceptions = [r for r in exceptions if r not in machine]
        import published_queryable
        qe = [r for r in exceptions if published_queryable.selected(r)]
        self.assertEqual(len(qe), 1)
        self.assertEqual(qe[0]["history"], published_queryable.linked(qe[0]))
        exceptions = [r for r in exceptions if r not in qe]
        self.assertCountEqual([r["history"] for r in exceptions],
                              ["api_raw_unknown", "api_raw_missing", "api_test_strict", "api_test_deprecated"])
        self.assertTrue(all(r["gate"] == "conditional" and r["suite"].startswith("versioned_api/")
                            and r["fileRequirements"][0]["serverParameters"] for r in exceptions))
        with self.assertRaisesRegex(ValueError, "missing"):
            unified.summarize(self.suites, self.rows[1:])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            unified.summarize(self.suites, self.rows + self.rows[-1:])

    def test_numeric_version_ranges_and_explicit_skips(self):
        self.assertGreater(unified.version("4.0.10"), unified.version("4.0.9"))
        self.assertEqual(unified.version("8"), unified.version("8.0.0"))
        old = gate({"maxServerVersion": "7.99.99"})
        self.assertEqual(unified.eligible(old, {})["gate"], "other-version")
        self.assertEqual(unified.eligible(old, {"skipReason": "disabled"})["gate"], "skip")
        self.assertEqual(unified.eligible({}, gate({"minServerVersion": "8.1"}))["gate"], "other-version")
        self.assertEqual(unified.eligible({}, gate({"minServerVersion": "8.0"}))["gate"], "candidate")
        for req in ({"maxServerVersion": "8.0"}, {"minServerVersion": "8.0.7"}):
            with self.assertRaisesRegex(ValueError, "patch-specific"):
                unified.eligible({}, gate(req))

    def test_requirements_remain_correlated_across_file_and_test(self):
        file = gate({"topologies": ["single"], "maxServerVersion": "7"},
                    {"topologies": ["replicaset"], "auth": True},
                    {"topologies": ["sharded-replicaset"]})
        test = gate({"topologies": ["single", "replicaset"]})
        self.assertEqual(unified.eligible(file, test), {"gate": "conditional", "ordinary": [],
                                                       "topologies": ["replicaset"]})
        self.assertEqual(unified.eligible(file, gate({"topologies": ["sharded"]}))["ordinary"], ["sharded"])
        self.assertEqual(unified.eligible(file, gate({"topologies": ["single"]}))["gate"], "no-common-topology")
        self.assertEqual(unified.eligible(file, gate({"csfle": True}))["gate"], "conditional")
        self.assertEqual(unified.eligible(gate({"topologies": ["load-balanced"]}), {})["ordinary"], [])
        with self.assertRaises(ValueError):
            unified.eligible({}, gate({"newRequirement": True}))

    def test_lookup_links_the_selected_test_in_the_pinned_release(self):
        suite = "crud/unified/bulkWrite-comment.json"
        [row] = unified.lookup(suite + "#0", self.rows, sources.C_DRIVER)
        self.assertIn(sources.C_DRIVER["revision"], row["source"])
        self.assertTrue(row["source"].endswith(suite + "#L53-L227"))
        self.assertEqual(row["expectations"]["events"], 3)
        self.assertEqual(len(unified.lookup(suite, self.rows, sources.C_DRIVER)), 3)
        for invalid in ("../" + suite, suite + "#3", suite + "#-1", suite + "#x", suite + "#01"):
            with self.assertRaises(ValueError):
                unified.lookup(invalid, self.rows, sources.C_DRIVER)

    def test_source_lines_survive_escaped_brackets_and_changed_indentation(self):
        docs = [{"prefix": "[]"}, {"nested": [{"x": 1}, {"y": "}]"}]}]
        for indent in (None, 2, 4):
            text = json.dumps({"tests": docs}, indent=indent)
            positions = list(unified.locations(text, docs))
            self.assertEqual(len(positions), len(docs))
            for doc, (first, last) in zip(docs, positions, strict=True):
                region = "\n".join(text.splitlines()[first - 1:last])
                self.assertIn(json.dumps(next(iter(doc))), region)
