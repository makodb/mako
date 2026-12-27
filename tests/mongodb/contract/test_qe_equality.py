import copy
import unittest

from mongo80 import qe_equality as e, queryable as q
from mongo80.terms import Violation, check
import conditional
import published_qe_equality as audit
import sources


class EqualityTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_all_original_tests_and_separate_histories(self):
        entries = [c for c in sources.rows("conditional") if c["model"] == "qe_equality"]
        self.assertEqual(entries, list(audit.cases(self.inputs)))
        self.assertEqual(len(entries), 14)
        self.assertEqual(sum(len(list(conditional.operation_sites(c))) for c in entries), 94)
        rejection, = [c for c in entries if "explicitHistory" not in c]
        self.assertEqual(rejection["operations"][-1]["expectError"], {"errorContains": "encrypt"})
        with self.assertRaises(ValueError):
            e.program(e.Case(e.UNINDEXED, 1), self.inputs)
        histories = e.histories(self.inputs)
        self.assertCountEqual([p.name for p in histories],
                              [c["explicitHistory"] for c in entries if "explicitHistory" in c] +
                              ["qe-equality-untranslated-" + name for name in ("create", "encrypt")])

    def test_tag_for_updated_document(self):
        case = e.Case(e.UPDATE, 1)
        row, = case.raw(self.inputs)
        vectors = e.fixture(self.inputs)
        self.assertEqual(row[q.SAFE], [vectors["tags"]["value456"]])
        example = dict(row, **{case.path: vectors["queries"]["value123"]})
        check(row, example, {})
        with self.assertRaises(Violation):
            check(row, {**example, q.SAFE: [vectors["tags"]["value123"]]}, {})
        changed = copy.deepcopy(self.inputs)
        tags = changed[0]["equality"]["tags"]
        tags["value456"] = tags["value123"]
        with self.assertRaises(ValueError):
            list(audit.cases(changed))

    def test_majority_lookup_precedes_use_of_alias(self):
        for i in (0, 1):
            case = e.Case(e.ALIAS, i)
            plan = e.program(case, self.inputs)
            lookup, = [s for s in plan.steps if s.request["api"].endswith("get_key_by_alt_name")]
            self.assertEqual(lookup.request["keyAltName"], "altname")
            key, = case.keys(self.inputs)
            check(lookup.expect.fields["reply"], key, {})
            with self.assertRaises(Violation):
                check(lookup.expect.fields["reply"], dict(key, _id=q.SECOND), {})
            option, = [s for s in plan.steps if "encryptedFieldsMap" in s.request]
            self.assertLess(plan.steps.index(lookup), plan.steps.index(option))
            self.assertEqual(option.request["encryptedFieldsMap"][q.NAMESPACE]["fields"][0]["keyId"], key["_id"])

    def test_untranslated_errors_are_distinct(self):
        explicit, create = e.untranslated(self.inputs)
        failure = explicit.steps[-3].expect
        self.assertEqual(failure.fields["events"], [])
        with self.assertRaises(Violation):
            check(failure.fields["message"], e.NO_KEYS, {})
        released = create.steps[-2].expect
        with self.assertRaises(Violation):
            check(released.fields["error"], {"domain": "server", "code": 1, "message": "keyAltName"}, {})
        self.assertEqual(len(create.steps[-1].expect.fields["rows"].members), 2)
