import json
import logging
import os
import unittest

import obligations
import public_logs
import sources
from mongo80 import pool_logs, topology_logs
from mongo80.terms import Violation, check


class SupplementalLogs(unittest.TestCase):
    def test_only_the_connection_id_sites_use_the_supplement(self):
        names = {p.name for p in pool_logs.histories() + pool_logs.installed()}
        total = 0
        for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True):
            name = row.get("poolObserver", {}).get("history")
            if name not in names:
                continue
            names.remove(name)
            primary = {k: v for k, v in row.items() if k != "poolObserver"}
            for site in entry["sites"]:
                if site.get("basis") == "driverLogs":
                    total += 1
                    self.assertEqual(site["observerHistory"], name)
                    self.assertEqual(obligations.disposition(primary, site)[0], "partial")
        self.assertFalse(names)
        self.assertEqual(total, 21)

    def test_command_pair_requires_matching_checkout_and_driver_identifiers(self):
        for index in (0, 1):
            step, = pool_logs.command(index).steps
            start, end = [dict(m.fields, driverConnectionId=7) for m in step.expect["messages"]]
            observed = {"status": step.expect["status"], "checkouts": [7], "messages": [start, end]}
            check(step.expect, observed, {})
            missing = dict(end, serverConnectionId=7)
            del missing["driverConnectionId"]
            for changed in (missing, dict(end, driverConnectionId=True), dict(end, driverConnectionId=8)):
                with self.assertRaises(Violation):
                    check(step.expect, dict(observed, messages=[start, changed]), {})
            with self.assertRaises(Violation):
                check(step.expect, dict(observed, checkouts=[2]), {})

    def test_debug_subscription_keeps_one_topology_and_restores_logger(self):
        logger = logging.getLogger("pymongo.topology")
        def state():
            return logger.level, logger.propagate, list(logger.handlers), os.environ.get(public_logs.LIMIT)

        before = state()
        step, = pool_logs.heartbeat("standalone", False).steps
        fields = {"serverPort": 1, "serverHost": "localhost", "driverConnectionId": 2,
                  "awaited": False, "topologyId": {"$oid": "owned"}}
        with public_logs.capture("topology") as journal:
            logger.debug(json.dumps(dict(fields, message=topology_logs.OPEN)))
            logger.debug(json.dumps(dict(fields, message=topology_logs.FAIL, topologyId={"$oid": "other"})))
            logger.info(json.dumps(dict(fields, message="wrong level")))
            logger.debug(json.dumps(dict(fields, message=topology_logs.START)))
            logger.debug(json.dumps(dict(fields, message=topology_logs.SUCCESS, durationMS=2.0,
                                         serverConnectionId=5, reply='{"ok": 1}')))
            logger.debug(json.dumps(dict(fields, message="after the required prefix")))
            messages = journal.messages("owned", step.request)
        self.assertEqual(before, state())
        check(step.expect["messages"], messages, {})
        del messages[-1]["serverConnectionId"]
        with self.assertRaises(Violation):
            check(step.expect["messages"], messages, {})
        with self.assertRaises(Violation):
            with public_logs.capture("topology"):
                raise Violation("observer aborted")
        self.assertEqual(before, state())
