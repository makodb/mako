from contextlib import nullcontext
import unittest
from unittest.mock import Mock, patch

import targets


class MongoReadiness(unittest.TestCase):
    def test_stop_before_first_attempt(self):
        for status in (0, 1, -9, 48):
            with self.subTest(status=status), patch.object(targets.socket, "create_connection") as connect:
                proc = Mock()
                proc.poll.return_value = status
                with self.assertRaisesRegex(targets.MongoReadinessError, f"status {status}") as failure:
                    targets.wait_for_mongodb(proc, 12345)
                self.assertIn(f"status {status}", str(targets.StartupError.readiness("router", failure.exception)))
                connect.assert_not_called()

    def test_live_process_crosses_deadline(self):
        proc = Mock()
        proc.poll.return_value = None
        with patch.object(targets.time, "monotonic", side_effect=[1, 1, 1 + targets.MONGO_START_SECONDS]), \
                patch.object(targets.time, "sleep") as sleep, \
                patch.object(targets.socket, "create_connection", side_effect=OSError("private")) as connect:
            with self.assertRaisesRegex(targets.MongoReadinessError, "no MongoDB listener within"):
                targets.wait_for_mongodb(proc, 12345)
        connect.assert_called_once()
        sleep.assert_called_once()

    def test_transient_refusal_and_success(self):
        proc = Mock()
        proc.poll.return_value = None
        with patch.object(targets.time, "sleep"), patch.object(targets.socket, "create_connection",
                                                             side_effect=[OSError(), nullcontext()]) as connect:
            self.assertEqual(targets.wait_for_mongodb(proc, 12345), 12345)
        self.assertEqual(connect.call_count, 2)
        connect.assert_called_with(("127.0.0.1", 12345), timeout=0.25)

    def test_private_details_never_enter_a_verdict(self):
        outside = RuntimeError("private logs and paths")
        self.assertEqual(str(targets.StartupError.readiness("member", outside)), "member")
        outside.__cause__ = targets.MongoReadinessError(48)
        reason = str(targets.StartupError.readiness("member", outside))
        self.assertIn("status 48", reason)
        self.assertNotIn("private", reason)
        redacted = RuntimeError("private deployment")
        redacted.__context__ = outside.__cause__
        self.assertEqual(str(targets.StartupError.readiness("member", redacted)), "member")
        with self.assertRaises(TypeError):
            targets.MongoReadinessError("secret")
