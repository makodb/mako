from dataclasses import replace
import socket
import threading
import unittest

import driver
import monitor_progress_target as target
from mongo80 import monitor_progress as model
from mongo80.terms import Violation, check


class MonitorProgress(unittest.TestCase):
    def test_both_orders_require_a_pending_operation_and_independent_poll(self):
        plans = model.histories()
        self.assertEqual({(p.held, p.steps[5].command) for p in plans},
                         {(i, name) for i in (0, 1) for name in ("insert", "ping")})
        for p in plans:
            self.assertTrue(model.registered(p))
            self.assertTrue(p.steps[3].request["signalWait"])
            self.assertTrue(p.steps[4].request["deferWait"])
            operation, push = p.steps[5:7]
            self.assertEqual(len(operation.expect.fields["logs"]), 3)
            self.assertEqual(push.request["count"], 2)
            self.assertEqual(push.request["waitFor"], "succeeded")
            for observation, keys in ((operation.expect.fields["duringHold"],
                                      ("waiting", "blocked", "separateSocket")),
                                     (push.expect.fields["progress"], ("secondPoll", "blocked"))):
                for key in keys:
                    with self.assertRaises(Violation):
                        check(observation, {**observation, key: False}, {})

    def test_stalled_socket_is_still_open(self):
        gates = target.Gates()
        self.assertFalse(gates.blocked())
        a, b = socket.socketpair()
        with a, b:
            gates.blocked_socket = b
            self.assertTrue(gates.blocked())
            gates.release.set()
            self.assertFalse(gates.blocked())
            gates.release.clear()
            a.shutdown(socket.SHUT_WR)
            self.assertFalse(gates.blocked())

    def test_gates_only_for_the_registered_pair_and_schedule(self):
        p = model.histories()[0]
        for ports in (27027, (1, 1), (True, 7), (1, 65536), (0, 2), (1, 2, 3)):
            with self.assertRaisesRegex(ValueError, "two distinct"):
                target.observe(None, ports, p)
        for changed in (replace(p, held=not p.held), replace(p, steps=p.steps[1:]),
                        replace(p, held=1), replace(p, profile="standalone")):
            with self.assertRaisesRegex(ValueError, "exact schedule"):
                target.observe(None, (27027, 27028), changed)
            with self.assertRaisesRegex(ValueError, "progress program"):
                with driver._live_calls(None, "", changed, None, selection_wait=threading.Event()):
                    self.fail("must reject before invoking the C client")
