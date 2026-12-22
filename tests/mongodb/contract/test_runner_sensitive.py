from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import runner_sensitive as model
from mongo80.terms import Long, Violation, check


def sample(name, body, reply):
    callbacks = []
    for phase, key, data in (("started", "command", body), ("succeeded", "reply", reply)):
        prefix = f"mongoc_apm_command_{phase}_get_"
        callbacks.append({"phase": phase, "calls": {prefix + "command_name": name, prefix + key: data}})
    return callbacks


class GreetingTests(unittest.TestCase):
    def test_redaction_precedes_the_runner_filter(self):
        for index, (names, sensitive) in model.CASES.items():
            plan = model.program(index)
            for actor, setting in enumerate(plan.settings):
                for j, name in enumerate(names):
                    step = plan.steps[actor * plan.width + 5 + j]
                    role = "isWritablePrimary" if name == "hello" else "ismaster"
                    callbacks = sample(name, {} if sensitive else {name: 1}, {} if sensitive else {"ok": 1, role: True})
                    events = driver.greeting_events(callbacks, setting)
                    expected = step.expect.fields["observed"]
                    key = f"client{actor}"
                    check(expected, {key: events}, {})
                    self.assertEqual(len(events), 0 if sensitive and not setting else 2)
                    with self.assertRaises(Violation):
                        check(expected, {"another": events}, {})
                    if sensitive:
                        for phase, field in ((0, "started_get_command"), (1, "succeeded_get_reply")):
                            pattern = step.expect.fields["callbacks"][phase]["calls"]["mongoc_apm_command_" + field]
                            with self.assertRaises(Violation):
                                check(pattern, {"speculativeAuthenticate": {}}, {})
                    if events:
                        with self.assertRaises(Violation):
                            check(expected, {key: events[::-1]}, {})

    def test_bindings_are_local_to_each_application(self):
        plan = model.program(6)
        env = {}
        for i in range(3):
            for j in range(2):
                calls = plan.steps[i * plan.width + 5 + j].expect.fields["callbacks"][0]["calls"]
                conn = calls["mongoc_apm_command_started_get_server_connection_id_int64"]
                check(conn, Long(i + 1), env)
                if j:
                    with self.assertRaises(Violation):
                        check(conn, Long(i + 2), env)

    def test_adapter_starts_each_actor_on_a_new_client_and_rejects_mutations(self):
        plan = model.program(3)
        def segment(binary, port, part):
            return [{"callbacks": sample("hello", {}, {})} if step.command else {} for step in part.steps]
        with patch.object(driver, "invoke", side_effect=segment) as invoke:
            outputs = driver.observe(None, 0, plan)
            self.assertEqual(invoke.call_count, 3)
            for step, out in zip(plan.steps, outputs, strict=True):
                if step.command:
                    check(step.expect.fields["observed"], out["observed"], {})
            with self.assertRaises(ValueError):
                driver.observe(None, 0, replace(plan, settings=(True,) * 3))
            self.assertEqual(invoke.call_count, 3)

    def test_mixed_callback_pair_cannot_hide_a_disclosed_reply(self):
        leaked = sample("hello", {}, {"ok": 1, "isWritablePrimary": True})
        plan = model.program(3)
        for i, setting in enumerate(plan.settings):
            expected = plan.steps[i * plan.width + 5].expect.fields["observed"]
            with self.assertRaises(Violation):
                check(expected, {f"client{i}": driver.greeting_events(leaked, setting)}, {})
        with self.assertRaises(ValueError):
            driver.greeting_events(sample("find", {}, {}), None)
