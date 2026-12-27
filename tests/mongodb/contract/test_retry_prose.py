from copy import deepcopy
import unittest

import contract
import retry_prose as prose
import sources


def suites():
    return {name: contract.compile_plans(name)
            for name in ("retry-pool", "retry-cmap", "retry-sequences", "retry-members", "retry-routers")}


class RetryProse(unittest.TestCase):
    def test_source_inventory(self):
        rows = sources.rows("retry_prose")
        self.assertEqual([r["kind"] for r in rows], ["reads"] * 8 + ["writes"] * 10)
        self.assertEqual([i for i, r in enumerate(rows) if r["requiresMMAPv1"]], [8])
        self.assertEqual([i for i, r in enumerate(rows) if not r["links"]], [8])
        self.assertEqual([i for i, r in enumerate(rows) if not r["cTests"]], [0, 9])
        self.assertEqual(len({c["registration"] for r in rows for c in r["cTests"]}), 20)
        self.assertEqual(sum(len(r["links"]) for r in rows), 26)
        self.assertEqual([len(s) for s in suites().values()], [2, 2, 10, 4, 6])

    def test_source_drift(self):
        for kind in prose.PROSE:
            text = "## Prose Tests\n"
            for k, n in prose.links():
                if k != kind:
                    continue
                if n.endswith(".1"):
                    text += f"### {n[0]}. Introduction\n"
                if "." not in n:
                    text += f"### {n}. " + ("MMAPv1" if (k, n) == prose.ENGINE else "Body") + "\n"
                elif k == prose.READS:
                    text += f"#### {n} Heading\n"
                else:
                    text += f"#### Case {n[-1]}: Heading\n"
            with self.subTest(kind=kind):
                end = "## Changelog\n"
                self.assertEqual(len(list(prose.sections(text + end, kind))), 8 if kind == prose.READS else 10)
                for change in (text + "### 7. Extra\n", text.replace("### 1.", "### 2.", 1),
                               text.replace("#### ", "##### ", 1), text.replace("Body", "MMAPv1", 1)):
                    with self.assertRaises(ValueError):
                        list(prose.sections(change + end, kind))
                code = "".join(f'{name}(void)\nTestSuite_AddFull(suite, "/retryable_{kind}/prose_test_{i}", {name}, 0);\n'
                               for (k, _), names in prose.FUNCTIONS.items() if k == kind for i, name in enumerate(names))
                self.assertTrue(prose.registrations(code, kind))
                for change in (code + code, code.replace("(void)", "(int a)", 1), code.replace("AddFull", "Add", 1)):
                    with self.assertRaises(ValueError):
                        prose.registrations(change, kind)

    def test_independent_pool_events_and_each_prose_citation_are_required(self):
        groups = suites()
        rows = sources.rows("retry_prose")
        rules = contract.rulebook()
        changed = deepcopy(rows)
        changed[0]["links"].pop()
        with self.assertRaisesRegex(ValueError, "mapping"):
            prose.validate(changed, groups, rules)
        with self.assertRaisesRegex(ValueError, "site"):
            prose.validate(rows, dict(groups, **{"retry-cmap": []}), rules)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            prose.validate(rows, dict(groups, **{"retry-pool": groups["retry-pool"] * 2}), rules)
        # A shared sequence still needs a reference to both numbered cases.
        rules["client.fault_retry_read_limit"]["evidence"] = [rows[6]["section"]]
        with self.assertRaisesRegex(ValueError, "citation 5"):
            prose.validate(rows, groups, rules)
