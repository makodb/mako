import unittest

from mongo80 import address_rules as policy


class AddressPolicyTests(unittest.TestCase):
    def test_address_lists_are_alternatives_and_documents_are_joint_requirements(self):
        client = {"clientSource": ["127.0.0.1", "127.0.1.0/24"]}
        server = {"serverAddress": ["127.0.2.0/24"]}
        for restrictions in ([client, server], [{**client, **server}]):
            for peer in ("127.0.0.1", "127.0.1.2"):
                self.assertTrue(policy.permits(restrictions, peer, "127.0.2.2"))
            for peer, listener in (("127.0.0.2", "127.0.2.2"), ("127.0.0.1", "127.0.1.2")):
                self.assertFalse(policy.permits(restrictions, peer, listener))
        for bad in ({"clientSource": []}, {"serverAddress": [False]}, {"unexpected": ["127.0.0.1"]}):
            with self.assertRaises(ValueError):
                policy.permits([bad], policy.LOCAL, policy.LOCAL)

    def test_catalog_histories_replace_each_restriction_and_preserve_identity(self):
        for plan in policy.histories():
            for i, step in enumerate(plan.steps):
                if {"address.user", "address.role"}.intersection(step.rules):
                    query = plan.steps[i + 1].request
                    self.assertTrue(query["showAuthenticationRestrictions"])
                    self.assertTrue(query["showPrivileges"])
            self.assertIn(plan.steps[-1].command, ("dropRole", "dropUser"))

    def test_authorized_connection_keeps_only_read_privilege(self):
        plan = policy.permitted()
        self.assertEqual(plan.profile, "secure")
        status, read, write, again = plan.steps[-4:]
        self.assertIn("client.address_login", status.rules)
        self.assertEqual(read.expect, again.expect)
        self.assertTrue(read.expect.fields["success"])
        self.assertFalse(write.expect.fields["success"])
