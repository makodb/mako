from dataclasses import replace
from pathlib import Path
import unittest
from unittest.mock import patch

import contract
import driver
import driver_model
import sources
from mongo80 import tls_streams as tls
from mongo80.terms import Binary, Unsupported, Violation, check


def calls(plan, api):
    return [s for s in plan.steps if s.request["api"] == "mongoc_" + api]


class TLSPrograms(unittest.TestCase):
    def test_tls_surface_and_ownership(self):
        public = {api for h in sources.rows("client")
                  if h["header"] == "mongoc-stream-tls.h" for api in h["exports"]}
        programs = contract.local_cases()[tls.SUITE]
        self.assertEqual(len(public), 3)
        self.assertEqual(len(programs), 8)
        self.assertLessEqual(public, {s.request["api"] for p in programs for s in p.steps})
        for p in programs:
            for s in p.steps:
                self.assertEqual(s.expect.fields["events"], [])
                self.assertIsNone(s.command)
                self.assertFalse({"port", "host", "address", "uri", "path"} & s.request.keys())
            for role in (tls.CLIENT, tls.SERVER):
                apis = [s.request["api"] for s in p.steps if s.request["role"] == role]
                self.assertEqual(apis.count("mongoc_stream_destroy"), 1)
                self.assertEqual(apis[-2:], ["mongoc_stream_close", "mongoc_stream_destroy"])
                self.assertNotIn("mongoc_socket_destroy", apis)
                for get in ("mongoc_stream_get_base_stream", "mongoc_stream_get_tls_stream"):
                    self.assertEqual(apis.count(get), 2 if p.name.endswith("buffered") else 1)

    def test_progress_and_blocking_are_distinct(self):
        plan = tls.program("resume")
        step, = calls(plan, "stream_tls_handshake")
        observed = {"value": False, "events": [], "wantsIO": True}
        check(step.expect, observed, {})
        for invalid in ({"value": True}, {"wantsIO": False}, {"error": {}}):
            with self.assertRaises(Violation):
                check(step.expect, {**observed, **invalid}, {})
        for name in ("dns", "ip", "buffered", "resume"):
            p = tls.program(name)
            block = calls(p, tls.HANDSHAKE)
            self.assertEqual([s.request["role"] for s in block], [tls.SERVER, tls.CLIENT])
            server, client = block
            self.assertIn("client.tls_sni", server.rules)
            self.assertNotIn("client.tls_sni", client.rules)
            observed = {"value": True, "events": []}
            host = "127.0.0.1" if name == "ip" else "localhost"
            indication = {"sniHost": host, "sniCount": 1}
            for bad in ({}, {"sniHost": host}, {**indication, "sniCount": 2},
                        {**indication, "sniHost": "wrong.example"}):
                with self.assertRaises(Violation):
                    check(server.expect, {**observed, **bad}, {})
            for s, extra in ((server, indication), (client, {})):
                check(s.expect, {**observed, **extra}, {})
                with self.assertRaises(Violation):
                    check(s.expect, {**observed, **extra, "error": {}}, {})
            for sent, read in zip(calls(p, "stream_writev"), calls(p, "stream_readv"), strict=True):
                self.assertNotEqual(sent.request["role"], read.request["role"])
                self.assertNotEqual(sent.request["split"], read.request["split"])
                data = sent.request["payload"]
                result = {"events": [], "value": read.request["size"], "data": data}
                check(read.expect, result, {})
                with self.assertRaises(Violation):
                    check(read.expect, {**result, "data": Binary(b"wrong")}, {})

    def test_terminal_failure_excludes_traffic(self):
        for name in (*tls.REJECT, "stall"):
            p = tls.program(name)
            self.assertFalse(calls(p, "stream_writev") or calls(p, "stream_readv"))
            block = calls(p, tls.HANDSHAKE)
            self.assertEqual(len(block), 1 if name == "stall" else 2)
            for s in block:
                error = {"streamSocket": True, "message": "handshake failed"}
                result = {"value": False, "events": [], "error": error}
                check(s.expect, result, {})
                for invalid in ({"message": ""}, {"streamSocket": False}):
                    with self.assertRaises(Violation):
                        check(s.expect, {**result, "error": {**error, **invalid}}, {})
                with self.assertRaises(Violation):
                    check(s.expect, {"value": False, "events": []}, {})

    def test_only_registered_programs_can_issue_private_material(self):
        with self.assertRaises(Unsupported):
            tls.program("foreign")
        plan = tls.program("untrusted")
        client = calls(plan, "stream_tls_new_with_hostname")[-1]
        with patch("transport.issue") as issue, patch("driver._invoke_direct") as run:
            for change in ({"name": "other"}, {"untrusted": 1}, {"path": "ca.pem"}):
                altered = replace(client, request={**client.request, **change})
                steps = tuple(altered if s is client else s for s in plan.steps)
                with self.assertRaisesRegex(ValueError, "unregistered"):
                    driver.invoke_tls("driver", replace(plan, steps=steps))
            run.assert_not_called()
            issue.assert_not_called()
            driver.invoke_tls("driver", plan)
            root = run.call_args.kwargs["cwd"]
            self.assertEqual(run.call_args.args[:3], (Path("driver").resolve(), plan, "--tls-pair"))
            self.assertEqual(issue.call_count, 2)
            self.assertEqual(issue.call_args.args, (root / "other",))
            self.assertFalse(root.exists())
        with patch("driver.invoke_tls", return_value=[]) as adapter:
            with self.assertRaisesRegex(Violation, "incomplete private driver observations"):
                driver_model.exercise_local("driver", plan)
            adapter.assert_called_once_with("driver", plan)
