from collections import Counter
from dataclasses import replace
import unittest
from unittest.mock import patch

import build_driver
import contract
import driver
from mongo80 import dns_txt
from mongo80.terms import Violation, check
import uri_trace


class TxtTests(unittest.TestCase):
    def test_all_inputs_are_private(self):
        programs = dns_txt.histories()
        self.assertEqual(programs, contract.local_cases()[dns_txt.SUITE])
        self.assertEqual((len(programs), sum(len(p.steps) for p in programs)), (15, 50))
        self.assertEqual(sum("txtRecord" in s.request for p in programs for s in p.steps), 17)
        with patch.object(driver, "_invoke_direct") as invoke:
            p = programs[0]
            driver.invoke_dns_txt("program", p)
            invoke.assert_called_once_with("program", p, "--dns-txt", "TXT observer")
            first, second, *tail = p.steps
            changed = replace(second, request={**second.request, "txtRecord": "replicaSet=other"})
            with self.assertRaises(ValueError):
                driver.invoke_dns_txt("program", replace(p, steps=(first, changed, *tail)))
        self.assertNotEqual(build_driver.env()["LD_LIBRARY_PATH"], build_driver.env(trace=True)["LD_LIBRARY_PATH"])
        self.assertEqual(driver.adapter_env(driver.TRACE_ADAPTER), build_driver.env(trace=True))

    def test_gated_trace_and_public_getter(self):
        get = dns_txt.precedence().steps[3]
        hidden = {"applied": True, "tracing": False, "logs": []}
        visible = {"applied": True, "tracing": True,
                   "logs": [{"level": "trace", "text": 'Cannot override URI option "authsource"'}]}
        observation = {"success": True, "events": [], "value": "original"}
        for data in (hidden, visible):
            check(get.expect, {**observation, "txt": data}, {})
        for data in ({**visible, "logs": []}, {**hidden, "applied": False},
                     {**visible, "logs": visible["logs"] + [{"level": "trace", "text": dns_txt.PASSWORD}]}):
            with self.assertRaises(Violation):
                check(get.expect, {**observation, "txt": data}, {})
        with self.assertRaises(Violation):
            check(get.expect, {**observation, "txt": visible, "value": "other"}, {})

    def test_offsets_and_forbidden_keys(self):
        errors = dns_txt.histories()[5:]
        positions = [p.steps[1].expect.fields["txt"].choices[0]["message"].required for p in errors]
        self.assertEqual(positions[3], "TXT record position 13 is invalid")
        self.assertEqual(positions[-1], "TXT record position 18 prohibited")
        for p in errors:
            step = p.steps[1]
            options = step.expect.fields["txt"].choices[0]
            observation = {**options, "message": options["message"].required}
            check(step.expect.fields["txt"], observation, {})
            for bad in ({"applied": True}, {"message": observation["message"] + dns_txt.PASSWORD}):
                with self.assertRaises(Violation):
                    check(step.expect.fields["txt"], {**observation, **bad}, {})

    def test_trace_replay_rejects_an_ordinary_build(self):
        with patch.object(driver, "invoke_dns_txt") as invoke, patch("driver_model.check_calls"):
            invoke.return_value = [{"txt": {"tracing": False}}]
            with self.assertRaisesRegex(Violation, "trace-enabled"):
                uri_trace.observe("adapter", dns_txt.precedence(), Counter())
