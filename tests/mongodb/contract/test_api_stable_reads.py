from dataclasses import replace
import unittest

from mongo80 import api_stable_reads as m
from mongo80.terms import Violation, check, same_pattern
import release_idl
import run
import sources


class StableReads(unittest.TestCase):
    def test_exact_stable_read_paths(self):
        rows = sources.rows("declarations")
        types = {r["symbol"]: r for r in rows if "command" not in r}
        paths = set()
        for row in rows:
            name = row.get("command")
            if name in m.PARAMS:
                for path, f in release_idl.declarations(row, types):
                    if f.get("stability") != "stable" or path.startswith("runtimeConstants."):
                        continue
                    if path == "exchange" or path.startswith("exchange."):
                        continue
                    paths.add((name, path))
        self.assertEqual(len(paths), 42)
        self.assertEqual(m.inputs(), paths)
        for name, path in sorted(paths):
            a, b = [m.variant(name, path, enabled, "chosen") for enabled in (False, True)]
            if path == "cursor.batchSize":
                self.assertEqual(b["cursor"].pop("batchSize"), 8)
            elif path in a:
                self.assertFalse(same_pattern(a[path], b[path]))
                b[path] = a[path]
            else:
                self.assertTrue(same_pattern(b.pop(path), m.PARAMS[name][path]))
            self.assertTrue(same_pattern(a, b), (name, path))

    def test_case_sensitive_and_insensitive(self):
        for name in ("find", "aggregate", "count"):
            _, binary, english, read = m.history(name, "collation", driver=False).steps
            for size, step in enumerate((binary, english), 1):
                if name == "count":
                    check(step.expect.fields["n"], size, {})
                else:
                    pattern = step.expect.fields["cursor"].fields["firstBatch"]
                    check(pattern, m.ROWS[:size], {})
                    with self.assertRaises(Violation):
                        check(pattern, m.ROWS[:3-size], {})

    def test_output_reset_and_monitoring(self):
        for path in m.OUTPUT_OPTIONS:
            h = m.history("aggregate", path, driver=True)
            _, seed, trial, read, delete, empty, good, copy, final = h.steps
            self.assertEqual(delete.expect.fields["reply"].fields["n"], len(m.ROWS))
            for s in (trial, good):
                cmd = s.expect.fields["events"][0]["command"].fields
                self.assertEqual(cmd["pipeline"][-1], {"$out": m.OUTPUT})
                self.assertTrue(cmd["apiStrict"])
                self.assertEqual(path in cmd, s == good)
            for s, rows in ((read, m.ROWS), (empty, []), (copy, m.ROWS), (final, m.ROWS)):
                check(s.expect.fields["reply"].fields["cursor"].fields["firstBatch"], rows, {})
            self.assertTrue(run.independent_tail(h, 3))
            self.assertFalse(run.independent_tail(replace(h, steps=(*h.steps[:-1], read)), 3))

    def test_command_variable_changes_the_selected_page(self):
        for name in ("find", "aggregate"):
            _, query, _ = m.combined(name, driver=False).steps
            expected = query.expect.fields["cursor"].fields["firstBatch"]
            check(expected, [{"_id": 3}, {"_id": 4}], {})
            with self.assertRaises(Violation):
                check(expected, [{"_id": 2}, {"_id": 3}], {})
            self.assertEqual(query.request["let"], {"minimum": 2})
