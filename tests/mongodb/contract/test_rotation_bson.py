"""Binary and scalar log messages retain typed diagnostic evidence."""

from dataclasses import replace
import unittest

import contract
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
        self.assertEqual(list(stable_client.ordinary(rotation_bson.programs())),
                         run.selected("log-comments", None))

    def test_reject_missing_duplicate_or_altered_records(self):
        for p in rotation_bson.programs():
            rotate = p.steps[2]
            cmd = {**rotate.request["command"], "$db": "admin"}
            comment = cmd["comment"]
            if type(comment) is Binary:
                cmd["comment"] = {"$binary": {"subType": "00", "base64": "d3Jvbmc="}}
            valid = line(cmd)
            file = replace(NEW, content=valid.encode())
            after = replace(AFTER, files={FILE: file, STAMP: OLD})
            rotation_bson.verify(rotate, BEFORE, after)
            check(p.steps[3].expect.fields["reply"], {"ok": 1, "totalLinesWritten": 1, "log": [valid]}, {})
            for invalid in (b"", file.content + b"\n" + file.content,
                            line({k: v for k, v in cmd.items() if k != "comment"}).encode(),
                            line({**cmd, "comment": 0 if type(comment) is bool else False}).encode()):
                with self.assertRaises(Violation):
                    bad = replace(file, content=invalid)
                    rotation_bson.verify(rotate, BEFORE, replace(after, files={FILE: bad, STAMP: OLD}))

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
