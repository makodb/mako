from copy import deepcopy
from dataclasses import replace
from pathlib import Path
import unittest

import contract
import driver
import run
import voter_target
from mongo80 import retry_members as model, voters
from mongo80.terms import Bind, DifferentFrom, Ref, TimeFloor


class RetryMembers(unittest.TestCase):
    def test_uri_and_deployment_gate(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans("retry-members"))
        self.assertEqual(run.selected("retry-members", None), [voters.bootstrap(), *plans])
        ports = (22004, 22005, 22006)
        for n, p in enumerate(plans):
            group = [voters.bootstrap(), p]
            uri = driver.connection_string(ports, p, None)
            for option in ("directConnection=false", "retryReads=true", "readPreference=primaryPreferred"):
                self.assertIn(option, uri)
            self.assertEqual("enableOverloadRetargeting=true" in uri, n in (0, 3))
            self.assertIsInstance(voter_target.deployment("mongodb", None, Path("."), group),
                                  voter_target.RetryGroup)
            with self.assertRaises(ValueError):
                voter_target.deployment("durable", None, Path("."), group)
            broken = deepcopy(p)
            broken.steps[4].request["command"]["data"]["errorCode"] = 91
            for bad in (broken, replace(p, position=0), replace(p, steps=p.steps[:-1])):
                with self.assertRaises(ValueError):
                    driver.connection_string(ports, bad, None)
                with self.assertRaises(ValueError):
                    voter_target.deployment("mongodb", None, Path("."), [group[0], bad])

    def test_only_opted_in_overload_moves_to_another_member(self):
        for n, p in enumerate(model.histories()):
            app, = (s for s in p.steps if s.command == "find")
            start, failed, retry, succeeded = app.expect.fields["attemptEvents"]
            self.assertEqual(start["host"], voters.MEMBERS["primary"])
            self.assertEqual(start["host"], failed["host"])
            self.assertEqual(failed["server"], Ref(start["server"].name, start["server"].kind))
            self.assertEqual(succeeded["host"], Ref(retry["host"].name))
            if n == 0:
                self.assertIs(type(retry["server"]), Bind)
                self.assertEqual(retry["server"].kind, DifferentFrom(failed["server"]))
                self.assertEqual(retry["host"].kind, model.stream_members.SECONDARY)
            else:
                self.assertEqual(retry["server"], failed["server"])
                self.assertEqual(retry["host"].kind, start["host"])
            a, b = [e["command"].fields for e in app.expect.fields["events"]]
            self.assertEqual(a["lsid"], b["lsid"])
            self.assertEqual(TimeFloor(a["readConcern"].fields["afterClusterTime"]),
                             b["readConcern"].fields["afterClusterTime"])
