from copy import deepcopy
import unittest

import contract
import sources
import transaction_prose as prose


class TransactionProse(unittest.TestCase):
    def test_two_sources_ten_cases(self):
        rows = sources.rows("transaction_prose")
        self.assertEqual(len(rows), 10)
        self.assertEqual(len({row["case"] for row in rows}), 10)
        self.assertEqual(sum("cTest" in row for row in rows), 4)
        self.assertEqual([row["case"] for row in rows if "booleanStatus" in row], ["value"])
        self.assertEqual(sum(row["section"].startswith(prose.TX) for row in rows), 4)
        sites = [site for row in rows for site in row["links"]]
        self.assertEqual(len(sites), 14)
        self.assertEqual(len({s["history"] for s in sites}), 14)
        self.assertEqual(len({s["suite"] for s in sites}), 7)
        self.assertEqual({s["driver"] for s in sites}, {"libmongoc", "PyMongo", "Rust"})
        self.assertEqual({s["profile"] for s in sites}, {"two-routers", "replica", "test-replica"})

    def test_missing_clause_source_or_program(self):
        rows = sources.rows("transaction_prose")
        suites = {s["suite"]: contract.compile_plans(s["suite"]) for row in rows for s in row["links"]}
        rules = contract.rulebook()
        self.assertIs(prose.validate(rows, suites, rules), suites)
        changed = deepcopy(rows)
        changed[-1]["cTest"] = changed[-2]["cTest"]
        with self.assertRaisesRegex(ValueError, "changed transaction"):
            prose.validate(changed, suites, rules)
        with self.assertRaisesRegex(ValueError, "missing transaction rule"):
            prose.validate(rows, {**suites, "transaction-pool": []}, rules)
        key = rows[1]["links"][0]["rule"]
        broken = {**rules, key: {**rules[key], "evidence": [rows[0]["section"]]}}
        with self.assertRaisesRegex(ValueError, "missing transaction prose citation"):
            prose.validate(rows, suites, broken)
