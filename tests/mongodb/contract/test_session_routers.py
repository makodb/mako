from dataclasses import replace
import unittest

import contract
import driver
import run
import voter_target
from mongo80 import replica, session_preference as model, voters
from mongo80.terms import Bind, Kind, Ref


class RoutedSessionCursors(unittest.TestCase):
    def test_read_preference_and_pinned_connection(self):
        setup, *plans = contract.compile_plans(model.ROUTERS)
        self.assertEqual(setup, model.bootstrap())
        self.assertEqual(plans, list(model.routers()))
        self.assertEqual(len(plans), 10)
        for plan in plans:
            with self.subTest(plan.name):
                uri = driver.connection_string(20190, plan, None)
                self.assertTrue(uri.startswith("mongodb://127.0.0.1:20190/"))
                self.assertNotIn("replicaSet", uri)
                mode, = [s.request["cursorPreference"] for s in plan.steps if s.request.get("keepCursor")]
                first, final = [s.expect.fields["events"][0] for s in plan.steps if model.ROUTE in s.rules]
                for event in (first, final):
                    cmd = event["command"]
                    if mode == "primary":
                        self.assertIn("$readPreference", cmd.absent)
                    else:
                        self.assertEqual(cmd.fields["$readPreference"], {"mode": mode})
                if model.balanced(plan):
                    self.assertIn("loadBalanced=true", uri)
                    self.assertNotIn("directConnection", uri)
                    self.assertEqual(first["service"], Bind("service", Kind.OBJECT_ID))
                    self.assertEqual(first["connection"], Bind("connection", Kind.POSITIVE_INT64))
                    self.assertEqual(final["service"], Ref("service"))
                    self.assertEqual(final["connection"], Ref("connection"))
                else:
                    self.assertIn("directConnection=false", uri)
                    self.assertIsNone(first["service"])
                    self.assertIsNone(final["service"])

    def test_owned_router_isolated_from_replica_discovery(self):
        init = model.bootstrap()
        p = next(model.routers())
        member = model.history(replica.VOTERS, "nearest")
        self.assertEqual(run.selected("client", p.name), [init, p])
        self.assertEqual(run.selected("wire", init.name), [init])
        grouped = list(run.deployments([voters.bootstrap(), init, p, member]))
        self.assertEqual(grouped, [(replica.VOTERS, [init, p]), (replica.VOTERS, [voters.bootstrap(), member])])
        for bad in ([p], [p, init], [init, p, p], [init, member], [init, replace(p, steps=p.steps[1:])]):
            with self.assertRaisesRegex(ValueError, "invalid session router group"):
                voter_target.require_session_group(bad)
        for port in ((20201, 20202, 20203), True, 0, 65536):
            with self.assertRaises(ValueError):
                driver.connection_string(port, p, None)
