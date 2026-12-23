import copy
import unittest

from mongo80 import classic as c, queryable as q
from mongo80.terms import Binary, Kind, Violation, check
import published_classic as audit
import sources


class LocalEncryptionTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_public_opaque_examples(self):
        rows = [row for row in sources.rows("conditional") if row["model"] == "classic_local"]
        self.assertEqual(rows, list(audit.cases(self.inputs)))
        self.assertEqual([item["explicitHistory"] for item in rows], [p.name for p in c.histories(self.inputs)])
        altered = copy.deepcopy(self.inputs)
        values = altered[0]["classic"]
        values["local"]["expected"] = values["named"]["expected"]
        with self.assertRaises(ValueError):
            list(audit.cases(altered))

    def test_local_and_named_providers_and_wire_types(self):
        for file in (c.LOCAL, c.NAMED):
            provider = c.Provider(file)
            key, _, expected = provider.fixtures(self.inputs)
            program = provider.program(self.inputs)
            configs = [s.request["providers"] for s in program.steps if "providers" in s.request]
            self.assertEqual([list(fields) for fields in configs], [[provider.provider]] * 2)
            first = next(s for s in program.steps if s.request["api"] == q.vault.PREFIX + "encrypt")
            self.assertEqual(first.expect.fields["value"], expected)
            self.assertEqual(key["masterKey"]["provider"], provider.provider)
            raw = program.steps[-1].expect.fields["rows"][0]
            self.assertEqual(raw[c.FIELD], expected)
            if file == c.LOCAL:
                self.assertEqual(raw["random"].kind, Kind.ENCRYPTED)
                with self.assertRaises(Violation):
                    check(raw, dict(raw, random=Binary(b"wrong", 6)), {"random": Binary(b"original", 6)})
