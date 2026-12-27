"""Binary and scalar log messages retain typed diagnostic evidence."""

from dataclasses import replace
import unittest

import contract
import ledger
import option_evidence
import run
from mongo80 import rotation, rotation_bson, rotation_option_pairs, stable_client
from mongo80.log_records import diagnostic_commands
from mongo80.terms import Binary, Violation, check, ok
from test_rotation import AFTER, BEFORE, FILE, NEW, OLD, STAMP, line


class RotationBson(unittest.TestCase):
    def test_message_interpretations_and_controls(self):
        plan = rotation_option_pairs.logging()
        reject = plan.steps[-1]
        self.assertEqual(reject.request["comment"], Binary(b"wrong"))
        self.assertEqual(reject.review.rule, "option.rotation_generic")
        self.assertEqual(reject.review.expect, ok())
        self.assertTrue(run.terminal_review(plan, len(plan.steps)))
        with self.assertRaises(Violation):
            check(reject.expect, {"ok": 1}, {})
        selected = run.selected("log-comments", None)
        self.assertEqual([*rotation_bson.histories(), *stable_client.ordinary(rotation_bson.programs())], selected)
        groups = list(run.deployments(selected))
        self.assertEqual(len(groups), 40)
        self.assertTrue(all(len(group) == 1 for _, group in groups))

    def test_external_archive_and_raw_record_are_bound_to_the_registered_call(self):
        wire = list(rotation_bson.histories())
        driver = list(rotation_bson.programs())
        self.assertEqual(len(wire), 20)
        for w, c in zip(wire, driver, strict=True):
            step = w.steps[3]
            call = c.steps[2]
            self.assertEqual(w.profile, c.profile)
            self.assertEqual(rotation_bson.action(call).request, step.request)
            self.assertEqual("log.reopen" in rotation_bson.action(call).rules, w.profile == rotation.REOPEN)
            self.assertEqual("log.rename" in step.rules, w.profile == rotation.RENAME)
            self.assertTrue(run.independent_tail(w, 4))
            self.assertFalse(run.independent_tail(w, 2))
            altered = replace(step, request={k: v for k, v in step.request.items() if k != "comment"})
            changed = replace(w, steps=(*w.steps[:3], altered, *w.steps[4:]))
            self.assertFalse(run.independent_tail(changed, 4))
            with self.assertRaisesRegex(ValueError, "private log"):
                contract.validate([changed], contract.rulebook())

    def test_generic_controls_cannot_satisfy_the_string_option(self):
        plans = list(rotation_bson.histories())
        counts, commands = ledger.options(plans, "logRotate")
        self.assertEqual(counts["genericRotationComments"], 16)
        cell, = [c for c in commands["logRotate"]["fields"] if c["path"] == "comment"]
        self.assertEqual((cell["occurrences"], cell["genericOccurrences"]), (4, 16))
        entries = {"logRotate": {"fields": [cell]}}
        def evidence(rows):
            return option_evidence.collect(entries, {"logRotate": [(p.steps[3],
                {"suite": "all", "history": p.name, "profile": p.profile, "step": 4, "verified": True})
                for p in rows]})
        self.assertEqual(evidence(plans), evidence(p for p in plans if type(p.steps[3].request["comment"]) is str))
        binary = plans[2].steps[3]
        for bad in (replace(binary, rules=()), replace(binary, request={**binary.request, "comment": 17}),
                    replace(binary, expect=ok(extra=1))):
            with self.assertRaisesRegex(ValueError, "expected string"):
                ledger.options([replace(plans[2], steps=(bad,))])

    def test_reject_missing_duplicate_or_altered_records(self):
        for p in rotation_bson.programs():
            rotate = p.steps[2]
            cmd = {**rotate.request["command"], "$db": "admin"}
            comment = cmd["comment"]
            if type(comment) is Binary:
                cmd["comment"] = {"$binary": {"subType": "00", "base64": "d3Jvbmc="}}
            valid = line(cmd)
            file = replace(NEW, content=valid.encode())
            archive, other = ((rotation.ARCHIVE, STAMP) if p.profile == rotation.REOPEN
                              else (STAMP, rotation.ARCHIVE))
            after = replace(AFTER, files={FILE: file, archive: OLD})
            rotation_bson.verify(rotate, BEFORE, after)
            with self.assertRaises(Violation):
                rotation_bson.verify(rotate, BEFORE, replace(after, files={FILE: file, other: OLD}))
            check(p.steps[3].expect.fields["reply"], {"ok": 1, "totalLinesWritten": 1, "log": [valid]}, {})
            for invalid in (b"", file.content + b"\n" + file.content,
                            line({k: v for k, v in cmd.items() if k != "comment"}).encode(),
                            line({**cmd, "comment": 0 if type(comment) is bool else False}).encode()):
                with self.assertRaises(Violation):
                    bad = replace(file, content=invalid)
                    rotation_bson.verify(rotate, BEFORE, replace(after, files={FILE: bad, archive: OLD}))

    def test_exact_binary_and_width(self):
        request = {"logRotate": 1, "comment": Binary(b"wrong"), "$db": "admin"}

        def compare(code, text="d3Jvbmc=", **other):
            payload = {"$binary": {"subType": code, "base64": text, **other}}
            return diagnostic_commands([line(dict(request, comment=payload))], [request])

        for width in ("0", "00"):
            self.assertTrue(compare(width))
        for code in ("000", "01", 0, False, ""):
            self.assertFalse(compare(code))
        self.assertFalse(compare("0", "d3Jvbmc"))
        self.assertFalse(compare("0", extra=True))

    def test_illegal_program_cannot_inherit_rotation_access(self):
        plan = next(stable_client.ordinary(rotation_bson.programs()))
        for altered in (replace(plan, profile=rotation.REOPEN), replace(plan, steps=plan.steps[1:])):
            with self.assertRaisesRegex(ValueError, "private log"):
                contract.validate([altered], contract.rulebook(), "client")
