import unittest

import reference_changes as changes


def snapshot(histories, sites, withheld=()):
    identity = dict(server="8.0", libmongoc="2.6", executables=dict(binarySHA256="db", routerBinarySHA256="router"))
    return changes.Snapshot("rev", "digest", identity, histories, {key: "test" for key in sites}, set(withheld))


class AuditChanges(unittest.TestCase):
    def test_same_name_does_not_mean_same_history(self):
        before = snapshot(dict(old="x", edited="y", same="z"), [
            ("main", "old", 1), ("main", "edited", 1), ("main", "same", 1),
            ("C", "same", None), ("main", "same", 2)], [("main", "same", 3)])
        after = snapshot(dict(new="x", edited="other", same="z"), [
            ("main", "new", 1), ("main", "edited", 1), ("main", "same", 1),
            ("C", "same", None), ("main", "same", 3)], [("main", "same", 2)])
        counts, cases = changes.compare(before, after)
        self.assertEqual(counts, dict(same=1, edited=1, added=1, dropped=1))
        for key in ("prior edit", "current edit", "now unchecked", "previously unchecked",
                    "added", "removed", "repeated"):
            self.assertEqual(cases["step", key], {"test": 1})
        self.assertEqual(cases["program", "repeated"], {"test": 1})
        self.assertIn("| Total | 4 | 4 | 1 | 1 |", changes.markdown(before, after))

    def test_position_includes_suite_and_program_not_comparisons(self):
        site = dict(suite="test", history="x", channel="peer", laterFailure={})
        index = dict(counts=dict(failedSteps=0, failedPrograms=1), topics={"test": [site]})
        before = snapshot({"x": "1"}, changes.positions(index))
        after = snapshot({"x": "1"}, [("different", "x", None)])
        after.identities["executables"]["driverSHA256"] = "recompiled"
        md = changes.markdown(before, after)
        self.assertIn("driverSHA256", md)
        self.assertIn("| test | 0 | 0 | 1 | 1 |", md)
        index["topics"]["test"].append(dict(site, channel="call", step=1))
        with self.assertRaisesRegex(ValueError, "repeated"):
            changes.positions(index)

    def test_unknown_history_and_different_releases_fail(self):
        a = snapshot({"x": "1"}, [("suite", "y", None)])
        b = snapshot({"y": "1"}, [("suite", "y", None)])
        with self.assertRaisesRegex(ValueError, "unbound"):
            changes.compare(a, b)
        a.identities["executables"]["binarySHA256"] = "changed"
        with self.assertRaisesRegex(ValueError, "binary"):
            changes.compare(a, b)
        a.identities["server"] = "changed"
        with self.assertRaisesRegex(ValueError, "release"):
            changes.compare(a, b)

    def test_reject_duplicate_and_short_hash(self):
        line = b"0" * 64 + b"  test\n"
        self.assertEqual(changes.history_hashes(line), {"test": "0" * 64})
        for invalid in (line + line, line[1:], line.replace(b"  ", b" ")):
            with self.assertRaisesRegex(ValueError, "manifest"):
                changes.history_hashes(invalid)
