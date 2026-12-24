"""Accept only registered rotation controls and check independent side effects."""

from dataclasses import replace
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import certificate_target
import contract
import ledger
import option_evidence
from mongo80 import rotation as log, rotation_option_pairs as cases
from mongo80.terms import OneOf, Violation, check, ok


class RotationOptionTests(unittest.TestCase):
    def test_exact_status_pair(self):
        raw = list(cases.histories(driver=False))
        self.assertEqual(list(cases.histories(driver=True)), [])
        _, manual = ledger.options(raw)
        choices = {k: manual[k] for k in cases.SCOPE}
        data = option_evidence.planned(choices, raw)
        self.assertEqual(data["totals"]["typePair"]["planned"], 2)
        control = raw[-1].steps[4]
        for value in (True, 1.0):
            check(control.expect, {"ok": value}, {})
            with self.assertRaises(Violation):
                check(control.expect, {"ok": value, "writeErrors": []}, {})
        changed = replace(control, expect=OneOf((ok(), ok(writeErrors=[]))))
        plan = replace(raw[-1], steps=(*raw[-1].steps[:4], changed, *raw[-1].steps[5:]))
        row, = option_evidence.planned({control.command: manual[control.command]}, [plan])["options"]
        self.assertNotIn("typePair", row)

    def test_rejected_comment_preserves_archive_and_active_bytes(self):
        plan = cases.logging()
        step = plan.steps[-1]
        self.assertEqual(step.invalid_type, "comment")
        old = log.Log((1, 1), b"earlier")
        active = log.Log((1, 2), b"active")
        before = log.Snapshot({log.ACTIVE: active, log.ARCHIVE: old}, 10)
        added = replace(active, content=b"active and more")
        log.verify(step, before, log.Snapshot({log.ACTIVE: added, log.ARCHIVE: old}, 11))
        for changed in ({log.ACTIVE: active}, {log.ACTIVE: old, log.ARCHIVE: old},
                        {log.ACTIVE: active, log.ARCHIVE: added},
                        {log.ACTIVE: replace(active, content=b"truncated"), log.ARCHIVE: old}):
            with self.assertRaises(Violation):
                log.verify(step, before, log.Snapshot(changed, 11))

    def test_invalid_certificate_message_installs_nothing(self):
        from types import SimpleNamespace
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        server = SimpleNamespace(profile=cases.replica.CERTS, data=Path(tmp.name))
        steps = cases.reload().steps
        self.assertEqual(steps[1].invalid_type, "message")
        self.assertIn("cert.retain", steps[3].rules)
        self.assertIn("cert.message", steps[4].rules)
        self.assertIn("cert.fresh", steps[6].rules)
        self.assertEqual(steps[2], steps[5])
        with patch.object(certificate_target.wire, "exchange") as send:
            certificate_target.perform(server, "held", 2, steps[1], {})
        send.assert_called_once_with("held", 2, steps[1], {})
        self.assertFalse(list(server.data.iterdir()))

    def test_changed_requests_rejected_before_dispatch(self):
        for plan in cases.histories(driver=False):
            steps = list(plan.steps)
            i = next(i for i, s in enumerate(steps) if s.invalid_type)
            step = steps[i]
            steps[i] = replace(step, request={**step.request, step.invalid_type: 8})
            with self.assertRaisesRegex(ValueError, "private certificate|private log rotation"):
                contract.validate([replace(plan, steps=tuple(steps))], {}, "wire")
