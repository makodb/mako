"""Check topology inputs, private grouping and observations for replica discovery."""

from dataclasses import replace
import unittest

import driver
import run
import voter_target
from mongo80 import member_discovery as members, member_scan as scans, replica
from mongo80.terms import Violation, check


class MemberScanTests(unittest.TestCase):
    def setUp(self):
        self.group = [members.history(), *scans.histories()]
        self.ports = (27011, 27012, 27013, 27014)
        self.hosts = [f"localhost:{p}" for p in self.ports]

    def test_bootstrap_before_each_subset(self):
        self.assertEqual(run.selected(members.SUITE, None), self.group)
        self.assertEqual(list(run.deployments(self.group)), [(replica.VOTERS, self.group)])
        first, second = self.group[:2]
        self.assertEqual(run.selected(members.SUITE, second.name), [first, second])
        for plans in ([second], [second, first], [first, second, second],
                      [first, replace(second, steps=second.steps[1:])]):
            with self.assertRaisesRegex(ValueError, "member discovery"):
                voter_target.discovery_selection(plans)

    def test_exact_seeds_and_direct_addresses(self):
        seeds = [(0,), (1,), (3,), (1, 3), (0,), (1,), (2,), (3,)]
        for i, (indices, p) in enumerate(zip(seeds, self.group[1:], strict=True)):
            uri = driver.connection_string(self.ports, p, None)
            self.assertEqual(uri.split("/")[2], ",".join(self.hosts[j] for j in indices))
            self.assertIn("directConnection=" + ("true" if i >= 4 else "false"), uri)
            self.assertEqual("replicaSet=" + replica.SET_NAME in uri, i < 4)
            self.assertEqual(sum(c.command == "find" for c in p.steps), int(4 <= i <= 6))

    def test_no_endpoint_replacement(self):
        p = self.group[1]
        for ports in (list(self.ports), self.ports[:3], (1, 2, 3, 3), (1, 2, 3, True), (1, 2, 3, 65536)):
            with self.assertRaisesRegex(ValueError, "owned endpoints"):
                driver.connection_string(ports, p, None)
        for other in (replace(p, endpoints=(1,)), replace(p, direct=True), replace(p, endpoints=(False,))):
            with self.assertRaisesRegex(ValueError, "owned endpoints"):
                driver.connection_string(self.ports, other, None)

    def test_exact_unordered_inventory(self):
        p = self.group[1]
        sample = p.steps[7]
        self.assertEqual(sample.request["sampleMembers"], True)
        rows = [{"host": self.hosts[i], "type": scans.TYPES[i], "roundTrip": 0} for i in (3, 1, 0)]

        def verify(data):
            value = dict(members=data, count=len(data), success=True, events=[])
            check(sample.expect, value, members.bindings(self.hosts))

        verify(rows)
        for bad in (rows[:-1], [rows[1], *rows[1:]], [dict(rows[0], roundTrip=-1), *rows[1:]],
                    [dict(rows[0], host=self.hosts[2]), *rows[1:]]):
            with self.assertRaises(Violation):
                verify(bad)
