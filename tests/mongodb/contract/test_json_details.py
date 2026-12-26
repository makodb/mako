from base64 import b64encode
from collections import Counter
import json
import unittest

import bsoncodec
import extended_cases
from mongo80 import extended_json, json_details
from mongo80.terms import Binary, Violation, check


class JsonDetails(unittest.TestCase):
    def test_only_necessary_padding_is_removed(self):
        cases = list(json_details.padding())
        self.assertEqual(len(cases), 28)
        totals = Counter()
        for plan in cases:
            step, = plan.steps
            fields = step.expect.fields
            if step.request["api"] != "bson_init_from_json":
                continue
            wrapper = json.loads(step.request["json"])["v"]["$binary"]
            value = fields["value"]
            subtype = int(wrapper["subType"], 16)
            totals[subtype, value["accepted"]] += 1
            if value["accepted"]:
                raw = value["document"]["v"]
                self.assertEqual(raw.subtype, subtype)
                self.assertEqual(wrapper["base64"], b64encode(raw.data).decode("ascii"))
            else:
                self.assertIn(wrapper["base64"], ("+w", "+/8"))
        self.assertEqual(totals, {(0, True): 4, (128, True): 4, (0, False): 2, (128, False): 2})

    def test_reordering_inner_extras_fails_even_when_the_mapping_matches(self):
        controls = list(json_details.references())
        self.assertEqual(len(controls), 16)
        for plan in controls:
            step, = plan.steps
            if not plan.name.endswith(("-extra-parse", "-extra-canonical", "-extra-relaxed")):
                continue
            expected = step.expect.fields["value"]
            parse = "inspectDocument" in step.request
            if parse:
                doc = expected["document"]
            else:
                doc = {"link": {**step.request["renderDocument"]["link"], "$id": {"$oid": extended_json.REF}}}
            for reverse in (False, True):
                link = dict(doc["link"])
                if reverse:
                    link["z"] = link.pop("z")
                value = {"link": link}
                raw = {"accepted": True, "document": Binary(bsoncodec.encode(value))} if parse else json.dumps(value)
                observed = {"value": raw}
                extended_cases.project(step.request, observed)
                if reverse:
                    with self.assertRaises(Violation):
                        check(expected, observed["value"], {})
                else:
                    check(expected, observed["value"], {})
