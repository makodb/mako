import unittest

from mongo80 import qe_pools as model
from mongo80.terms import Bind, Ref, Unsupported, Violation, check
import sources


class EncryptedPools(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.programs = {p.name.removeprefix("qe-pools-"): p for p in model.histories(cls.inputs)}

    def test_client_ownership_and_cache(self):
        for mode in ("shared", "dedicated", "twice"):
            steps = self.programs[mode].steps
            reads = [s for s in steps if s.request.get("qePool") and s.command == "find"]
            self.assertEqual([s.request["borrower"] for s in reads], [0, 1])
            ops = [s.request["api"].removeprefix(model.POOL) for s in steps if "borrower" in s.request]
            self.assertEqual(ops, ["pop", "pop", "mongoc_collection_find_with_opts",
                                   "mongoc_collection_find_with_opts", "push", "push"])
            first, second = [s.expect.fields["events"] for s in reads]
            self.assertEqual([e["pool"] for e in first], ["application", "application" if mode == "shared" else "vault"])
            self.assertEqual([e["pool"] for e in second], ["application"])
            session = first[0]["command"].fields["lsid"]["id"]
            self.assertIsInstance(session, Bind)
            self.assertEqual(second[0]["command"].fields["lsid"]["id"], Ref(session.name, session.kind))
            self.assertTrue(first[1]["command"].fields["lsid"]["id"].fresh)
            close = [s for s in steps if s.command == "endSessions"]
            self.assertEqual([s.request["qePool"] for s in close],
                             ["application"] if mode == "shared" else ["application", "vault"])
            sessions = [s.expect.fields["events"][0]["command"].fields["endSessions"] for s in close]
            self.assertEqual([[v["id"].name for v in bag.members] for bag in sessions],
                             [["app", "keys"]] if mode == "shared" else [["app"], ["keys"]])
            for bag in sessions:
                with self.assertRaises(Violation):
                    check(bag, [], {})

    def test_rejection_is_scoped(self):
        for mode, detail in model.REJECTIONS.items():
            steps = self.programs[mode].steps
            reject, = [s for s in steps if model.INVALID in s.rules]
            fields = reject.expect.fields
            self.assertEqual(fields["invalidState"], mode == "twice")
            self.assertEqual(fields["invalidArg"], mode != "twice")
            check(reject.expect, dict(fields, error=1, message=detail), {})
            with self.assertRaises(Violation):
                check(reject.expect, dict(fields, error=1, message=detail, success=True), {})
            self.assertEqual(any("borrower" in s.request for s in steps), mode == "twice")
            self.assertEqual(steps[-1].request["clientSlot"], 1)
        with self.assertRaises(Unsupported):
            model.program("missing", self.inputs)
