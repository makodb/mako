from copy import deepcopy
import unittest

import contract
import crud_prose as prose
import sources


class CrudProse(unittest.TestCase):
    def test_the_public_test_number_and_c_registration_must_agree(self):
        text = "".join(f"### {n}. " + ("*Removed*" if n == 13 else "Example") + "\n"
                       + ("Removed.\n" if n == 10 else "Body.\n") for n in prose.links())
        c = "".join(f'prose_test_{n}(void *ctx)\n"/crud/prose_test_{n} [lock:live-server]", prose_test_{n},\n'
                    for n in sorted(prose.REGISTERED))
        self.assertEqual(len(prose.extract(text, c)), 23)
        for spec, source in ((text + "### 24. New\n", c), (text + "### 2. Duplicate\n", c),
                             (text.replace("Removed.", "Active."), c),
                             (text, c.replace(", prose_test_15,", ", prose_test_14,")),
                             (text, c.replace("prose_test_1(void *ctx)", "renamed(void)"))):
            with self.assertRaises(ValueError):
                prose.extract(spec, source)

    def test_the_two_selections_preserve_the_limits_of_the_c_interface(self):
        rows = sources.rows("crud_prose")
        self.assertEqual([r["number"] for r in rows if r["removed"]], [10, 13])
        self.assertEqual([r["number"] for r in rows if "registration" in r], [*range(1, 13), 15, 17])
        self.assertEqual(rows[4]["links"], rows[20]["links"])
        self.assertFalse(rows[12]["links"])
        self.assertEqual({r["number"]: r["disposition"] for r in rows if r["disposition"] != "scenario"},
                         {10: "release-only", 13: "removed", 14: "generic-command", 17: "partial", 19: "related-only"})
        self.assertEqual(len(contract.compile_plans("crud-prose")), 25)  # includes replica setup
        self.assertEqual(len(contract.compile_plans("crud-prose-faults")), 9)

    def test_shared_history_does_not_replace_an_independent_source_or_a_missing_site(self):
        rows = sources.rows("crud_prose")
        clients = contract.compile_plans("crud-prose")
        controls = contract.compile_plans("crud-prose-faults")
        rules = contract.rulebook()
        for key, value in (("disposition", "scenario"), ("links", []), ("removed", True)):
            changed = deepcopy(rows)
            changed[18][key] = value
            with self.assertRaisesRegex(ValueError, "mapping 19"):
                prose.validate(changed, clients, controls, rules)
        with self.assertRaisesRegex(ValueError, "rule site 5"):
            prose.validate(rows, clients, [p for p in controls if not p.name.endswith("_21")], rules)
        rule = "client.fault_bulk_concerns"
        rules[rule]["evidence"] = [ref for ref in rules[rule]["evidence"] if "#L136-" not in ref]
        with self.assertRaisesRegex(ValueError, "citation 5"):
            prose.validate(rows, clients, controls, rules)
