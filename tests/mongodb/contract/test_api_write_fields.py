from copy import deepcopy
from dataclasses import replace
import unittest

from mongo80 import api_write_fields as m
from mongo80.terms import Violation, check, same_pattern
import run
import sources
import strict_fields


class StrictWrites(unittest.TestCase):
    def test_strict_request_changes_only_one_field_in_each_encoding(self):
        declared = strict_fields.inventory(sources.rows("declarations"))
        names = {"insert", "update", "delete", "findAndModify", "bulkWrite"}
        roots = strict_fields.roots(declared, names)
        self.assertEqual(len(roots), 22)
        for driver in (False, True):
            pairs = []
            for h in m.histories(driver=driver):
                _, trial, read, good, final = h.steps[-5:]
                body, control = [s.request["command"] if driver else s.request for s in (trial, good)]
                stripped = deepcopy(body)
                candidates = []
                for p, value in m.FIELDS[trial.command].items():
                    parent, _, key = p.rpartition(".")
                    target = stripped
                    if parent.endswith("[]"):
                        target = stripped[parent[:-2]][-1]
                    elif parent:
                        target = stripped.get(parent, {})
                    if key in target and same_pattern(target[key], value):
                        candidates.append(p)
                        del target[key]
                path, = candidates
                self.assertTrue(same_pattern(stripped, control))
                mode = getattr(trial, "sequence", None)
                pairs.append((trial.command, path, mode))
                self.assertEqual(getattr(good, "sequence", None), mode)
                self.assertEqual(read.command, final.command)
                self.assertEqual(read.request, final.request)
                self.assertFalse(same_pattern(read.expect, final.expect))
                if driver:
                    self.assertNotIn("apiStrict", body)
                    self.assertTrue(trial.expect.fields["events"][0]["command"].fields["apiStrict"])
                    self.assertEqual(trial.expect.fields["error"].fields["code"], 323)
            expected = [(cmd, path, None) for cmd, path in roots]
            if not driver:
                expected.extend((cmd, path, m.SEQUENCES[cmd]) for cmd, path in roots if cmd in m.SEQUENCES)
            self.assertCountEqual(pairs, expected)

    def test_second_bulk_item_prevents_first_insert(self):
        h = m.history("bulkWrite", "ops[].sort", driver=False, sequences=True)
        seed, trial, before, command, after = h.steps
        self.assertEqual(trial.sequence, ("ops", "nsInfo"))
        first, second = trial.request["ops"]
        self.assertEqual(first["document"], m.ADDED)
        self.assertEqual(second["sort"], m.KEY)
        self.assertNotIn("sort", command.request["ops"][1])
        partial = {"ok": 1., "nErrors": 1, "nInserted": 1}
        with self.assertRaises(Violation):
            check(trial.expect, partial, {})
        rows = before.expect.fields["cursor"].fields["firstBatch"]
        check(rows, [m.START], {})
        with self.assertRaises(Violation):
            check(rows, [m.START, m.ADDED], {})
        check(after.expect.fields["cursor"].fields["firstBatch"], [m.CHANGED, m.ADDED], {})
        for index in (2, 3, 4):
            self.assertTrue(run.independent_tail(h, index))
        self.assertFalse(run.independent_tail(h, 1))
        self.assertFalse(run.independent_tail(replace(h, steps=(seed, trial, before, command, before)), 2))

    def test_nested_legacy_roles_leave_the_other_constants_unchanged(self):
        for name in ("findAndModify", "update"):
            h = m.history(name, m.ROLES, driver=False)
            trial, good = [deepcopy(h.steps[i].request) for i in (1, 3)]
            self.assertEqual(trial["runtimeConstants"].pop("userRoles"), [])
            self.assertEqual(trial, good)
            self.assertEqual(set(good["runtimeConstants"]), {"clusterTime", "localNow"})
