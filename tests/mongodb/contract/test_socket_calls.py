from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import driver_model
import sources
from mongo80 import socket_calls as model
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class SocketPrograms(unittest.TestCase):
    def test_every_socket_function_has_a_local_witness(self):
        public = {api for h in sources.rows("client")
                  if h["header"] in ("mongoc-socket.h", "mongoc-stream-socket.h") for api in h["exports"]}
        programs = contract.local_cases()[model.SUITE]
        self.assertEqual(len(programs), 10)
        selected = {s.request["api"] for p in programs for s in p.steps}
        self.assertEqual(len(public), 19)
        self.assertLessEqual(public, selected)
        for p in programs:
            self.assertEqual(p.profile, model.PROFILE)
            for s in p.steps:
                self.assertEqual(s.expect.fields["events"], [])
                self.assertIsNone(s.command)
                self.assertFalse({"port", "host", "address", "uri"} & s.request.keys())

    def test_accept_deadline_on_an_unconnected_listener(self):
        for unit in ("ms", "us"):
            plan = model.deadline(unit)
            self.assertEqual([s.request["role"] for s in plan.steps], [model.LISTENER] * len(plan.steps))
            timed = plan.steps[-2]
            self.assertEqual(timed.request["deadlineUnit"], unit)
            self.assertEqual(timed.request["api"], "mongoc_socket_accept")
            good = {"events": [], "value": False, "guardExpired": False, "elapsedMS": Long(118)}
            check(timed.expect, good, {})
            for change in ({"value": True}, {"elapsedMS": Long(117)}, {"elapsedMS": Long(0)},
                           {"elapsedMS": 120}, {"guardExpired": True, "elapsedMS": Long(1000)}):
                with self.assertRaises(Violation):
                    check(timed.expect, {**good, **change}, {})
        with self.assertRaises(Unsupported):
            model.deadline("s")

    def test_direction_order_and_queued_data_after_close(self):
        for direction in (model.CLIENT, model.SERVER):
            for vector in (True, False):
                steps = model.transfer(direction, vector).steps
                sent, = [s for s in steps if s.request["api"].startswith("mongoc_socket_send")]
                self.assertEqual(sent.request["role"], direction)
                self.assertEqual(bool(sent.request["split"]), vector)
                reads = [s for s in steps if s.request["api"] == "mongoc_socket_recv"]
                self.assertTrue(all(s.request["role"] != direction for s in reads))
                self.assertEqual(b"".join(s.expect.fields["data"].data for s in reads), sent.request["payload"].data)
                self.assertEqual(reads[-1].expect.fields["value"], 0)
                for observation in ({"value": -1, "data": Binary(b"")}, {"value": 0},
                                    {"value": 0, "data": Binary(b"\0")}):
                    with self.assertRaises(Violation):
                        check(reads[-1].expect, {**observation, "events": []}, {})
                self.assertEqual([s.expect.fields["value"] for s in steps
                                  if s.request["api"] == "mongoc_socket_check_closed"], [False, False, True])

    def test_timeout_and_retry_are_disjoint_and_recovery_clears_both(self):
        for wait in (0, 25):
            errors = [s for s in model.retry(wait).steps if s.request["api"] == "mongoc_socket_errno"]
            self.assertEqual([s.expect.fields["value"] for s in errors], ["ETIMEDOUT" if wait else "EAGAIN", "none"])
            program = model.stream(wait)
            for api, before in (("stream_timed_out", wait > 0), ("stream_should_retry", wait == 0)):
                values = [s.expect.fields["value"] for s in program.steps if s.request["api"] == "mongoc_" + api]
                self.assertEqual(values, [before, False])
            reads = [s for s in program.steps if s.request["api"] == "mongoc_stream_readv"]
            with self.assertRaises(Violation):
                check(reads[0].expect, {"value": -1, "events": [], "data": Binary(b"")}, {})
            with self.assertRaises(Violation):
                check(reads[-1].expect, {"value": len(model.PAYLOAD), "events": [],
                                         "data": Binary(model.PAYLOAD[::-1])}, {})
            for role in (model.CLIENT, model.SERVER):
                last = [s.request["api"] for s in program.steps if s.request["role"] == role][-2:]
                self.assertEqual(last, ["mongoc_stream_close", "mongoc_stream_destroy"])
        for invalid in (True, -1, 1000):
            with self.assertRaises(Unsupported):
                model.stream(invalid)

    def test_only_registered_programs_reach_their_own_mode(self):
        case = model.retry(0)
        original = case.steps[0]
        changed = replace(original, request={**original.request, "port": 27017})
        with patch("driver.subprocess.run") as execute:
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_sockets("driver", replace(case, steps=(changed, *case.steps[1:])))
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_parser("driver", case)
            execute.assert_not_called()
        values = [{**step.expect.fields} for step in case.steps]
        for value in values:
            if value["value"] is model.Kind.NONEMPTY:
                value["value"] = "localhost"
        with patch("driver.invoke_sockets", return_value=values) as adapter:
            driver_model.exercise_local("driver", case)
            adapter.assert_called_once_with("driver", case)
            values[-1]["events"] = [{"name": "ping"}]
            with self.assertRaises(Violation):
                driver_model.exercise_local("driver", case)
