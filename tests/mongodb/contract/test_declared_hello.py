"""Hello declaration shapes and connection reuse after a rejected option."""

from dataclasses import replace
import unittest

import contract
import ledger
import option_evidence
from mongo80 import declared_hello as hello, stable_client
from mongo80.terms import Long, Number, ObjectId, Violation, check, same_pattern


class DeclaredHello(unittest.TestCase):
    def test_wrong_inputs_never_supply_syntax_credit(self):
        plans = list(hello.histories(driver=False))
        totals, commands = ledger.options(plans)
        self.assertEqual(len(plans), 13)
        self.assertEqual(totals["syntaxInvalidOccurrences"], 1)
        inputs = {f["path"]: f for f in commands["hello"]["syntax"]["inputs"]}
        self.assertEqual(inputs["saslSupportedMechs"]["occurrences"], 1)
        for path, plan in zip(hello.CASES, plans, strict=True):
            valid, *steps = plan.steps
            self.assertEqual(len(steps), 4 if path in ("compression", "topologyVersion.counter") else 2)
            for bad, after in zip(steps[::2], steps[1::2], strict=True):
                self.assertTrue(option_evidence.only_change(bad.request, valid.request, path))
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                self.assertEqual(after.request, {"hello": 1, "$db": "admin"})
                self.assertEqual(after.expect.fields["ok"], Number(1))

    def test_connection_identity_and_topology_types(self):
        plan = next(hello.histories(driver=False))
        reply = {"ok": 1, "isWritablePrimary": True, "connectionId": 1, "maxWireVersion": 25,
                 "topologyVersion": {"processId": ObjectId(bytes(range(12))), "counter": Long(0)}}
        env = {}
        check(plan.steps[0].expect, reply, env)
        check(plan.steps[2].expect, {**reply, "connectionId": Long(1)}, env)
        for invalid in ({"connectionId": 2}, {"maxWireVersion": 24},
                        {"topologyVersion": {**reply["topologyVersion"], "counter": 0}}):
            with self.assertRaises(Violation):
                check(plan.steps[2].expect, {**reply, **invalid}, env)

    def test_exact_compressor_program_and_distinct_widths(self):
        plans = {p.name: p for p in hello.histories(driver=False)}
        plan = plans["typed_hello_compression"]
        self.assertTrue(contract.registered_compression(plan, "wire"))
        first = plan.steps[0]
        modified = replace(first, request={**first.request, "compression": ["zlib"]})
        other = replace(plan, steps=(modified, *plan.steps[1:]))
        self.assertFalse(contract.registered_compression(other, "wire"))
        counter = plans["typed_hello_topologyVersion_counter"]
        self.assertEqual(counter.steps[0].request, counter.steps[3].request)
        self.assertFalse(same_pattern(counter.steps[0].request, counter.steps[3].request))

    def test_client_calls_omit_internal_handshakes(self):
        plans = list(stable_client.ordinary(hello.histories(driver=True)))
        self.assertEqual(len(plans), 10)
        for plan in plans:
            for index, step in enumerate(plan.steps):
                self.assertNotIn("internalClient", step.request["command"])
                self.assertEqual(step.expect.fields["success"], index % 2 == 0)
                event, = step.expect.fields["events"]
                self.assertTrue(same_pattern(event["command"].fields, step.request["command"]))
