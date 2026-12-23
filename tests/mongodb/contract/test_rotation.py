from dataclasses import replace
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import contract
import log_target
import run
import targets
from mongo80 import rotation as logs
from mongo80.terms import Violation

FILE = logs.ACTIVE
STAMP = FILE + ".2023-11-14T22-13-20"
OLD = logs.Log((1, 1), b"original")
NEW = logs.Log((1, 2), logs.COMMENT.encode())
BEFORE = logs.Snapshot({FILE: OLD}, 1700000000.3)
AFTER = logs.Snapshot({FILE: NEW, STAMP: OLD}, 1700000000.5)


class RotationTests(unittest.TestCase):
    def test_never_accepts_an_empty_rotation_or_lost_bytes(self):
        step = logs.schedule(logs.RENAME).steps[-2]
        logs.verify(step, BEFORE, AFTER)
        for changed in ({FILE: OLD}, {FILE: OLD, STAMP: OLD}, {STAMP: OLD},
                        {FILE: NEW, STAMP: replace(OLD, content=b"other")},
                        {FILE: NEW, STAMP: replace(OLD, identity=(1, 4))},
                        {FILE: replace(NEW, content=b""), STAMP: OLD}):
            with self.assertRaises(Violation):
                logs.verify(step, BEFORE, replace(AFTER, files=changed))

    def test_utc_seconds_checked_against_both_bounds(self):
        step = logs.schedule(logs.RENAME).steps[-2]
        for bad in (STAMP + ".bak", STAMP[:-2] + "19", STAMP[:-2] + "21",
                    STAMP.replace("-11-", "-14-"), STAMP.replace("-11-", "-2-"), logs.ARCHIVE):
            with self.assertRaises(Violation):
                logs.verify(step, BEFORE, replace(AFTER, files={FILE: NEW, bad: OLD}))

    def test_external_move_preserves_bytes_and_requires_use_of_new_file(self):
        rotate, activity = logs.schedule(logs.REOPEN).steps
        after = replace(AFTER, files={logs.ARCHIVE: OLD, FILE: NEW})
        logs.verify(rotate, BEFORE, after)
        with self.assertRaises(Violation):
            logs.verify(rotate, BEFORE, AFTER)
        current = replace(NEW, content=NEW.content + b"more")
        logs.verify(activity, after, replace(after, files={logs.ARCHIVE: OLD, FILE: current}))
        for bad in (after.files, {FILE: current}, {FILE: current, logs.ARCHIVE: replace(OLD, content=b"new")}):
            with self.assertRaises(Violation):
                logs.verify(activity, after, replace(after, files=bad))

    def test_rejected_command_preserves_destination(self):
        step = logs.schedule(logs.RENAME).steps[0]
        logs.verify(step, BEFORE, BEFORE)
        for bad in (AFTER.files, {FILE: NEW}, {FILE: replace(OLD, content=b"")}):
            with self.assertRaises(Violation):
                logs.verify(step, BEFORE, replace(AFTER, files=bad))

    def test_move_only_in_private_deployment(self):
        with tempfile.TemporaryDirectory() as root:
            folder = Path(root)
            active = folder / FILE
            active.write_bytes(OLD.content)
            step = logs.schedule(logs.REOPEN).steps[0]
            target = targets.Deployment("memory", "unused", folder)
            with self.assertRaises(ValueError):
                log_target.prepare(target, step)
            target.profile = logs.REOPEN
            before = log_target.prepare(target, step)
            self.assertFalse(active.exists())
            self.assertEqual(log_target.capture(target).files[logs.ARCHIVE], before.files[FILE])
            active.symlink_to(folder / logs.ARCHIVE)
            with self.assertRaises(Violation):
                log_target.capture(target)

    def test_readiness_requires_a_completed_application_request(self):
        target = type("Private", (), {"profile": logs.RENAME, "port": 12345})
        with patch("log_target.wire.connect") as connect, patch("log_target.wire.exchange") as exchange:
            exchange.side_effect = Violation("not ready")
            with self.assertRaisesRegex(Violation, "not ready"):
                log_target.ready(target)
            connect.assert_called_once_with(target.port)
            exchange.assert_called_once_with(connect.return_value.__enter__.return_value, 1, logs.readiness(), {})

    def test_isolated_and_fixed_plans(self):
        groups = list(run.deployments(run.selected("log-rotation", None)))
        self.assertEqual(len(groups), 7)
        for profile in logs.MODES:
            plain = logs.schedule(profile, False).steps[0]
            self.assertNotIn("comment", plain.request)
            self.assertIn("log.comment", logs.schedule(profile).steps[-2].rules)
            combined = logs.schedule(profile, both=True).steps[-2]
            self.assertEqual(combined.request, {"logRotate": 1, "comment": logs.COMMENT, "$db": "admin"})
            self.assertIn("log.comment", combined.rules)
        self.assertTrue(all(len(group) == 1 for _, group in groups))
        with self.assertRaisesRegex(ValueError, "private log"):
            contract.validate([replace(logs.schedule(logs.REOPEN), profile=logs.RENAME)], contract.rulebook())
