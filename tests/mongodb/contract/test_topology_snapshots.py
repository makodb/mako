from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import apm, replica, topology_snapshots as model
from mongo80.terms import Violation, check


class TopologyCopies(unittest.TestCase):
    def test_callbacks_cover_owned_descriptions_and_final_releases(self):
        plans = list(contract.compile_plans(model.SUITE))
        self.assertEqual(plans, model.histories())
        for plan in plans:
            opens, pop, ping, push, close, first, last = plan.steps[2:]
            self.assertEqual(opens.request["copyAt"], pop.request["count"])
            self.assertEqual(ping.command, "ping")
            self.assertEqual(push.request["api"], "mongoc_client_pool_push")
            self.assertEqual(close.request["api"], "mongoc_client_pool_destroy")
            self.assertEqual(set(apm.getters(close)), {model.PREFIX + s for s in (
                "new_copy", "get_servers", "type", "has_readable_server", "has_writable_server")})
            for step, name, count in ((first, "opening", 1), (last, "ready", 0)):
                self.assertEqual(step.request, {"api": model.PREFIX + "destroy", "snapshot": name})
                check(step.expect, {"success": True, "logs": [], "events": [], "remaining": count}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"success": True, "logs": [], "events": [], "remaining": count + 1}, {})

    def test_copies_keep_distinct_roles_and_filter_only_replica_reads(self):
        roles = {"standalone": ("Single", ["Standalone"]),
                 replica.ROUTERS: ("Sharded", ["Mongos", "Mongos"]),
                 replica.VOTERS: ("ReplicaSetWithPrimary", ["RSSecondary", "RSPrimary", "RSSecondary"])}
        prefix = model.PREFIX
        for profile, (name, members) in roles.items():
            voter = profile == replica.VOTERS
            rows = []
            for ready in (False, True):
                initial = "ReplicaSetNoPrimary" if voter else "Unknown"
                rows.append({prefix + "new_copy": True, prefix + "type": name if ready else initial,
                             prefix + "get_servers": members if ready else [],
                             prefix + "has_writable_server": ready,
                             prefix + "has_readable_server": {"default": ready, "secondary": ready,
                                                             "taggedSecondary": ready and not voter,
                                                             "taggedPreferred": ready}})
            expected = model.history(profile).steps[-3].expect.fields["discovery"]
            check(expected, rows, {})
            for invalid in (rows[::-1], rows[1:] * 2, rows[:1]):
                with self.assertRaises(Violation):
                    check(expected, invalid, {})
            for idx in range(2):
                for suffix, bad in (("get_servers", members[:-1] if idx else ["Unknown"]),
                                    ("has_writable_server", not bool(idx)), ("new_copy", False)):
                    invalid = deepcopy(rows)
                    invalid[idx][prefix + suffix] = bad
                    with self.assertRaises(Violation):
                        check(expected, invalid, {})
                for key in rows[idx][prefix + "has_readable_server"]:
                    invalid = deepcopy(rows)
                    flags = invalid[idx][prefix + "has_readable_server"]
                    flags[key] = not flags[key]
                    with self.assertRaises(Violation):
                        check(expected, invalid, {})

    def test_no_unregistered_callback_or_handle_lifetime(self):
        plan = model.history("standalone")
        steps = plan.steps
        for invalid in (steps[:-1], steps[:-2] + steps[-2:-1] * 2,
                        steps[:2] + (replace(steps[2], request={**steps[2].request, "copyAt": 2.0}),) + steps[3:],
                        steps[:6] + (steps[-1],) + steps[6:]):
            bad = replace(plan, steps=invalid)
            with self.assertRaises(ValueError):
                contract.validate([bad], contract.rulebook(), "client")
            with self.assertRaises(ValueError):
                driver.connection_string(11001, bad, None)
        for port in (True, -1, 65536, (1, 2)):
            with self.assertRaises(ValueError):
                driver.connection_string(port, plan, None)
