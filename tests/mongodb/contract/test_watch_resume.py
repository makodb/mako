from copy import deepcopy
import unittest

import contract
import driver
import loss
import sources
from mongo80 import watch_resume as model
from mongo80.terms import Long, Ref, Unsupported


class WatchResume(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("watch_resume")}
        cls.cases = {k: model.compile_program(r) for k, r in cls.rows.items()}

    def test_version_and_label_gate_do_not_use_the_old_numeric_list(self):
        self.assertNotIn((model.LABELS, 12), self.rows)
        labeled = model.action(self.rows[model.LABELS, 0]["fault"])
        other = model.action(self.rows[model.LABELS, 17]["fault"])
        self.assertEqual(labeled["error"]["code"], other["error"]["code"])
        self.assertTrue(model.resumable(labeled))
        self.assertFalse(model.resumable(other))
        self.assertFalse(model.resumable({"error": {"code": 50}}))
        for key in ((model.LABELS, 16), (model.ALLOW, 0), (model.ALLOW, 17)):
            self.assertTrue(model.resumable(model.action(self.rows[key]["fault"])))

    def test_one_attempt_uses_the_cached_position_and_same_session(self):
        for key, (plan, offsets) in self.cases.items():
            call = plan.steps[offsets[2]]
            first = plan.steps[offsets[0]].expect.fields["batches"][0]
            starts = call.expect.fields["events"]
            if model.STOP in call.rules:
                self.assertEqual(len(starts), 1)
                self.assertFalse(call.expect.fields["success"])
                self.assertEqual(plan.steps[offsets[2] + 1].expect.fields["code"],
                                 self.rows[key]["fault"]["data"]["errorCode"])
                continue
            failed, _, resume = starts
            token = first["postBatchResumeToken"]
            self.assertEqual(resume["command"].fields["pipeline"], [{"$changeStream": {"resumeAfter": Ref(token.name)}}])
            self.assertEqual(failed["command"].fields["lsid"], resume["command"].fields["lsid"])
            self.assertEqual(failed["command"].fields["getMore"], Ref(first["id"].name))
            self.assertEqual(call.expect.fields["deliveredBatch"]["count"], 1)

    def test_preserve_all_empty_batches_and_reject_count_mismatch(self):
        entries = [{"name": n} for n in ("getMore", "killCursors", "aggregate", "getMore", "getMore")]
        batches = [{"id": Long(8), "count": count} for count in (0, 0, 1)]
        observed = {"events": entries, "batches": batches}
        driver.watch_batches(observed)
        self.assertEqual(observed["events"], entries[:3])
        self.assertEqual([p["batch"] for p in observed["emptyBatches"]], batches[:-1])
        self.assertEqual(observed["deliveredBatch"], batches[-1])
        with self.assertRaisesRegex(ValueError, "unmatched"):
            driver.watch_batches({"events": entries, "batches": batches[:1]})

    def test_fault_boundary_excludes_other_commands_and_reply_loss(self):
        for cmd, action in (("insert", "close"), ("getMore", "lose")):
            with self.assertRaises(ValueError):
                loss.Attempts([], [cmd], [action], watch=True)
        row = deepcopy(self.rows[model.LABELS, 17])
        row["fault"]["data"]["failCommands"] = ["find"]
        with self.assertRaises(Unsupported):
            model.compile_program(row)
