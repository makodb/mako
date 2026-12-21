import unittest

from mongo80 import encrypted_metadata as meta
from mongo80.terms import Violation, check


class MetadataBoundaryTests(unittest.TestCase):
    def test_generic_command_uses_a_fresh_catalog(self):
        raw = {meta.declaration(name).steps[0].request["$db"] for name in ("path", "keyId")}
        driver = {step.request["database"] for step in meta.declare().steps}
        self.assertEqual((len(raw), len(driver)), (2, 1))
        self.assertTrue(raw.isdisjoint(driver))

    def test_required_fields_are_removed_independently(self):
        for name in ("keyId", "path"):
            before, create, after, ordinary, final = meta.declaration(name).steps
            self.assertEqual(before.expect, after.expect)
            self.assertNotEqual(after.expect, final.expect)
            self.assertNotIn("encryptedFields", ordinary.request)
            [field] = create.request["encryptedFields"]["fields"]
            self.assertEqual({**field, name: meta.FIELD[name]}, meta.FIELD)
            self.assertNotIn(name, field)
            check(create.expect, {"ok": 0, "errmsg": "invalid field"}, {})
            with self.assertRaises(Violation):
                check(create.expect, {"ok": 1}, {})
        with self.assertRaises(ValueError):
            meta.missing("unknown")

    def test_empty_compaction_map_and_ordinary_control(self):
        (_, compact, _), (_, plain, _), (_, declared, _) = list(meta.requests("r", "c"))
        self.assertEqual(compact, {meta.COMPACT: "c", "compactionTokens": {}})
        self.assertEqual(plain["ops"], declared["ops"])
        self.assertEqual(plain["nsInfo"], [{"ns": "r.c"}])
        [entry] = declared["nsInfo"]
        self.assertEqual(entry["encryptionInformation"]["schema"], {"r.c": {"fields": [meta.FIELD]}})
        self.assertEqual(entry["ns"], "r.c")
        for op in plain["ops"]:
            self.assertNotIn(meta.FIELD["path"], op["document"])
        with self.assertRaises(Violation):
            check(meta.REJECTION, {"ok": 0, "errmsg": "denied", "cursor": {}}, {})

    def test_access_denial_has_read_controls(self):
        client = meta.restricted()
        self.assertEqual(client.profile, "secure")
        attempts = [i for i, c in enumerate(client.steps) if "client.metadata_access" in c.rules]
        self.assertEqual(len(attempts), 3)
        for i in attempts:
            before, attempt, after = client.steps[i - 1:i + 2]
            self.assertEqual(before.command, "find")
            self.assertEqual(before.expect, after.expect)
            self.assertIs(attempt.expect.fields["success"], False)
        calls = meta.declare().steps
        self.assertEqual([step.expect.fields["success"] for step in calls], [True, False, True, True, True])
