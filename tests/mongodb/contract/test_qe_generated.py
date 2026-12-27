import unittest

from mongo80 import qe_generated as model
from mongo80.terms import Bind, Ref, Unsupported, Violation, check
import sources


class GeneratedKeys(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.programs = {p.name.removeprefix("qe-generated-"): p for p in model.histories(cls.inputs)}

    def step(self, name):
        step, = [s for s in self.programs[name].steps if s.request["api"].endswith("_create_encrypted_collection")]
        self.assertTrue(step.request["vault"])
        self.assertEqual(step.request["clientSlot"], 1)
        return step

    def test_mixed_and_multiple_identifiers(self):
        for name, slots in (("fixed", []), ("pair", [0, 1]), ("mixed", [1])):
            step = self.step(name)
            supplied = step.request["opts"]["encryptedFields"]["fields"]
            result = step.expect.fields
            self.assertEqual(result["input"], step.request["opts"])
            events = result["events"]
            self.assertEqual([e["name"] for e in events],
                             ["insert"] * len(slots) + ["create"] * 3 + ["createIndexes"])
            fields = result["output"]["encryptedFields"]["fields"]
            for index, item in enumerate(supplied):
                uid = fields[index]["keyId"]
                if index in slots:
                    doc = events[slots.index(index)]["command"].fields["documents"][0]
                    self.assertIsNone(item["keyId"])
                    self.assertIsInstance(uid, Ref)
                    self.assertEqual(doc["_id"], Bind(uid.name, uid.kind, fresh=True))
                else:
                    self.assertEqual(item["keyId"], uid)
            self.assertEqual(len({r["keyId"] for r in fields}), len(fields))
            self.assertEqual(events[-2]["command"].fields["encryptedFields"]["fields"], fields)
        self.assertIn("output", self.step("no-output").expect.absent)

    def test_partial_creation_has_persistent_postconditions(self):
        for name, keys, states in (("missing", 0, 0), ("bad-id", 0, 2), ("partial", 1, 2)):
            fields = self.step(name).expect.fields
            self.assertFalse(fields["success"])
            self.assertEqual([e["name"] for e in fields["events"]],
                             ["insert"] * keys + (["create"] * 3 if states else []))
            vault, catalog = self.programs[name].steps[-2:]
            self.assertNotIn("clientSlot", vault.request)
            self.assertNotIn("clientSlot", catalog.request)
            raw = vault.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            listed = catalog.expect.fields["rows"]
            self.assertEqual((len(raw.members), len(listed.members)), (keys, states))
            if keys:
                with self.assertRaises(Violation):
                    check(raw, [], {})
                with self.assertRaises(Violation):
                    check(listed, [], {})
        with self.assertRaises(Unsupported):
            model.program("missing-key-id", None)
