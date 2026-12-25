from collections import Counter
from dataclasses import replace
from unittest.mock import patch
import unittest

import contract
import driver
from mongo80 import public_suffix as model
from mongo80.terms import Unsupported
import sources


class PublicSuffixTests(unittest.TestCase):
    def test_prose_answers_and_source_lines(self):
        rows = sources.rows("suffix_examples")
        self.assertEqual([r["public"] for r in rows], [True, False] * 6 + [True])
        self.assertEqual(Counter(r["line"] for r in rows),
                         {2: 2, 515: 2, 635: 2, 636: 1, 655: 1, 5775: 2, None: 3})
        self.assertEqual([r["suffix"] for r in rows],
                         ["com.ac"] * 2 + ["b.ck"] * 2 + ["abc.nom.br"] * 2 + ["ck"] * 2 +
                         ["nosuchtld"] * 2 + ["xn--p1ai"] * 2 + ["xn--55qx5d.cn"])

    def test_prevailing_rule_preserves_markers_and_boundaries(self):
        rules = model.ListRules("cn\n公司.cn\n*.公司.cn\n!政府.公司.cn\n!公司.tw\n")
        self.assertEqual(rules.lookup("公司.CN")["rule"], "公司.cn")
        self.assertEqual(rules.lookup("a.b.XN--55QX5D.CN")["suffix"], "b.xn--55qx5d.cn")
        self.assertEqual(rules.lookup("abc.政府.公司.cn")["suffix"], "xn--55qx5d.cn")
        self.assertEqual(rules.lookup("xn--55qx5d.tw")["suffix"], "tw")
        self.assertFalse(rules.lookup("com.nosuchcn")["public"])
        self.assertEqual(rules.lookup("cn")["rule"], "cn")
        for name in ("", ".cn", "cn.", "x..cn", "*.cn"):
            with self.assertRaises(Unsupported):
                rules.lookup(name)
        for text in ("cn", "cn\r\n", "cn\n\n", "a.*.cn\n", "!cn\n", "cn\ncn\n", "// cn\n"):
            with self.assertRaises(Unsupported):
                model.ListRules(text)

    def test_uri_label_count_branch_is_independent_of_lookup(self):
        rows = sources.rows("suffix_examples")
        plans = model.histories(rows)
        self.assertEqual(contract.local_cases()[model.SUITE], plans)
        self.assertEqual([r["domain"] for r, p in zip(rows, plans, strict=True) if len(p.steps) == 1],
                         ["ck", "nosuchtld", "xn--p1ai"])
        self.assertEqual(sum(len(p.steps) for p in plans), 33)
        with self.assertRaises(Unsupported):
            model.histories([{**rows[0], "public": False}])
        with patch.object(driver, "_invoke_direct") as invoke:
            driver.invoke_parser("program", plans[0])
            invoke.assert_called_once_with("program", plans[0], "--parse-uri", "URI parser")
            with self.assertRaises(ValueError):
                driver.invoke_parser("program", replace(plans[0], steps=plans[1].steps))
