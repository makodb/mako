from copy import deepcopy
from dataclasses import replace
import unittest
from urllib.parse import parse_qs, urlparse

import contract
import driver
from mongo80 import balanced, balanced_logs as model
from mongo80.terms import HexObjectId, ObjectId, Violation, check
import obligations
import published_balanced_logs as audit
import run
import sources


class BalancedLogTests(unittest.TestCase):
    def test_only_the_four_balanced_sources_use_these_c_programs(self):
        rows = [(r, e) for r, e in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if audit.selected(r)]
        self.assertEqual(len(rows), 4)
        self.assertEqual(sum(len(e["sites"]) for _, e in rows), 32)
        self.assertCountEqual([r["history"] for r, _ in rows], [p.name for p in model.published()])
        for row, entry in rows:
            self.assertTrue(all(s["status"] == "modeled" for s in entry["sites"]))
            obligations.check_case(row, entry)
            with self.assertRaises(ValueError):
                audit.linked(dict(row, testIndex=1))
            altered = deepcopy(entry["sites"][-1])
            altered["subject"] = "unrelated"
            with self.assertRaises(ValueError):
                audit.disposition(row, altered)

    def test_single_seed_and_public_pool_observers(self):
        programs = contract.compile_plans(model.SUITE)
        self.assertEqual(programs, model.histories())
        plans = run.selected(model.SUITE, None)
        self.assertEqual(list(run.deployments(plans)),
                         [(model.PROFILE, [balanced.bootstrap(), p]) for p in programs])
        for p in programs:
            parsed = urlparse(driver.connection_string(32221, p, None))
            self.assertEqual(parsed.netloc, "127.0.0.1:32221")
            opts = parse_qs(parsed.query)
            self.assertEqual(opts["loadBalanced"], ["true"])
            self.assertEqual(opts["directConnection"], ["false"])
            if p == model.selection():
                self.assertEqual(opts["heartbeatFrequencyMS"], ["500"])
            for port in ((1, 2), False, 65536):
                with self.assertRaises(ValueError):
                    driver.connection_string(port, p, None)
            with self.assertRaises(ValueError):
                driver.connection_string(32221, replace(p, retry_writes=True), None)

    def test_log_hex_string_matches_the_bson_id(self):
        messages = [m for step in audit.log_steps(model.service()) for m in step.expect.fields["logs"]]
        self.assertEqual(len(messages), 4)
        oid = ObjectId(bytes(range(12)))
        env = {model.SERVICE.name: oid}
        for m in messages:
            data = m["calls"][model.log.DATA]
            self.assertNotIn("serviceId", data.absent)
            term = data.fields["serviceId"]
            self.assertEqual(term, HexObjectId(model.SERVICE))
            check(term, oid.data.hex(), env)
            check(term, oid.data.hex().upper(), env)
            for bad in (oid, None, "0" * 24, oid.data.hex()[:-1]):
                with self.assertRaises(Violation):
                    check(term, bad, env)

    def test_wait_and_lifecycle_are_specific_to_a_single_logical_service(self):
        required = model.lifecycle().steps[3].expect
        observed = {"success": True, "events": [], "logs": [],
                    "topologies": [{"type": "LoadBalanced"}] * 2, "descriptions": [{"type": "LoadBalancer"}]}
        check(required, observed, {})
        for unexpected in (dict(observed, descriptions=[{"type": "Mongos"}]),
                           dict(observed, topologies=[{"type": "Unknown"}, {"type": "LoadBalanced"}])):
            with self.assertRaises(Violation):
                check(required, unexpected, {})
        closed = model.lifecycle(logs=True).steps[-1]
        self.assertNotIn("ignoreMessages", closed.request)
        self.assertEqual(len(closed.expect.fields["logs"]), 7)
