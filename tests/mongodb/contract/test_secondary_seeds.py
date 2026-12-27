"""Check the target, role and postcondition independently of selection success."""

from copy import deepcopy
from urllib.parse import parse_qs, urlsplit
import unittest

import driver
import run
import secondary_target
from mongo80 import catalog_enumeration, replica, secondary_seeds as model, voters
from mongo80.terms import Violation, check


class SecondarySeeds(unittest.TestCase):
    def test_single_secondary_uris_and_predicted_roles(self):
        roles = []
        for p in model.histories():
            step, = p.steps
            address = urlsplit(driver.connection_string(27018, p, None))
            self.assertEqual(address.netloc, "localhost:27018")
            opts = parse_qs(address.query)
            self.assertEqual(opts.get("directConnection"), (["false"], ["true"], None)[p.index % 3])
            self.assertEqual(opts.get("replicaSet"), [voters.NAME] if p.index >= 3 else None)
            self.assertEqual(opts["retryWrites"], ["false"])
            roles.append(step.expect.fields["events"][0]["member"])
        self.assertEqual(roles, ["primary", "secondary", "secondary", "primary", "secondary", "primary"])

    def test_registration_prevents_unknown_settings_and_duplicate_trials(self):
        plans = model.histories()
        setup = voters.bootstrap()
        catalog = catalog_enumeration.program("secondary", "names")
        group, = run.deployments([setup, catalog, *plans])
        self.assertEqual(group, (replica.VOTERS, [setup, catalog, *plans]))
        with self.assertRaisesRegex(ValueError, "duplicate secondary seed"):
            list(run.deployments([setup, plans[0], plans[0]]))
        changed = deepcopy(plans[2])
        changed.steps[0].request["observeSecondarySeed"]["directConnection"] = False
        with self.assertRaises(ValueError):
            driver.connection_string(27018, changed, None)
        with self.assertRaises(ValueError):
            list(run.deployments([setup, changed]))
        for port in ("27018", True, 0, 65536):
            with self.assertRaises(ValueError):
                driver.connection_string(port, plans[0], None)

    def test_correct_result_on_the_wrong_endpoint_is_a_failure(self):
        for p in model.histories():
            step, = p.steps
            doc = step.request["document"]
            ack = step.expect.fields["success"]
            event = {"name": "insert", "database": model.DATABASE, "server": 1,
                     "command": {"insert": step.request["collection"], "documents": [doc]}}
            result = {"success": ack, "events": [event], "before": [], "after": [doc] if ack else [],
                      "topology": {"before": True, "after": True}}
            if ack:
                result.update(reply={"insertedCount": 1})
            else:
                result.update(error={"domain": "server", "code": 10107, "message": "not primary"})
            event["host"] = "localhost:27017" if ack else "127.0.0.1:27018"
            correct = secondary_target.identify(deepcopy(result), 27017, 27018)
            check(step.expect, correct, {})
            with self.assertRaises(Violation):
                check(step.expect, dict(correct, after=[] if ack else [doc]), {})
            event["host"] = "localhost:27018" if ack else "localhost:27017"
            with self.assertRaises(Violation):
                check(step.expect, secondary_target.identify(deepcopy(result), 27017, 27018), {})
            event["host"] = "localhost:27019"
            with self.assertRaises(Violation):
                secondary_target.identify(result, 27017, 27018)
