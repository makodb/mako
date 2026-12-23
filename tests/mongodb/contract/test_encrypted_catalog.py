import unittest

from mongo80 import encrypted_catalog as qe
from mongo80.terms import Long, Violation, check


class EncryptedDeclarations(unittest.TestCase):
    def test_single_query_with_exact_range_parameters(self):
        for array in (False, True):
            query = qe.encrypted(qe.RANGE, array=array, **qe.STATES)
            predicate = qe.schema(query)
            check(predicate, query, {})
            other = qe.encrypted(qe.RANGE, array=not array, **qe.STATES)
            check(predicate, other, {})
            for field, value in (("precision", 0), ("sparsity", 2), ("trimFactor", 0),
                                 ("min", 1), ("max", 101.0), ("contention", Long(2))):
                with self.assertRaises(Violation):
                    check(predicate, qe.encrypted({**qe.RANGE, field: value}, array=array, **qe.STATES), {})
            with self.assertRaises(Violation):
                check(predicate, {**query, "fields": query["fields"] * 2}, {})
            with self.assertRaises(Violation):
                check(predicate, {**query, "escCollection": qe.ECOC}, {})

    def test_compaction_has_empty_state_and_correlates_owner_identity(self):
        plan = qe.compact("default")
        step, = [s for s in plan.steps if s.command == qe.COMPACT]
        self.assertEqual(step.request["compactionTokens"], {"private": qe.INERT})
        self.assertEqual(len(qe.INERT.data), 32)
        self.assertEqual(sum(s.command == "find" for s in plan.steps), 6)
        check(step.expect, {"ok": 1, "stats": qe.statistics()}, {})
        for name, fields in qe.statistics().items():
            for key in fields:
                for wrong in (Long(1), 0, False):
                    stats = qe.statistics()
                    stats[name][key] = wrong
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "stats": stats}, {})
        for h in qe.histories():
            if not h.name.startswith("qe_compact_"):
                continue
            self.assertEqual(h.profile, "replica")
            descriptions = [s for s in h.steps if s.command == "listCollections" and not s.request["nameOnly"]]
            a, *rest = [s for s in descriptions if s.request["filter"]["name"] == qe.RECORDS]
            def owner(s):
                return s.expect.fields["cursor"].fields["firstBatch"][0].fields["info"].fields["uuid"]
            self.assertIsInstance(owner(a), qe.Bind)
            self.assertEqual(len(rest), 2 if h.name == "qe_compact_bad_type" else 1)
            for b in rest:
                self.assertIsInstance(owner(b), qe.Ref)
                self.assertEqual(owner(a).name, owner(b).name)
            self.assertEqual(h.steps[-1].request["filter"]["name"], qe.ECOC + ".compact")

    def test_failed_compaction_keeps_the_original_queue_until_retry(self):
        plan = qe.compact("bad_type", token="invalid", accepted=False)
        a, b, c = [s for s in plan.steps if "qe.rename" in s.rules]
        self.assertEqual([s.request["filter"]["name"] for s in (a, b, c)], [qe.ECOC, qe.TEMP, qe.ECOC])
        env = {}
        old = qe.Binary(b"a" * 16, 4)
        new = qe.Binary(b"b" * 16, 4)
        def verify(s, name, uid):
            entry, = s.expect.fields["cursor"].fields["firstBatch"]
            check(entry, {"name": name, "type": "collection", "info": {"uuid": uid}}, env)
        verify(a, qe.ECOC, old)
        with self.assertRaises(Violation):
            verify(b, qe.TEMP, new)
        verify(b, qe.TEMP, old)
        with self.assertRaises(Violation):
            verify(c, qe.ECOC, old)
        verify(c, qe.ECOC, new)
