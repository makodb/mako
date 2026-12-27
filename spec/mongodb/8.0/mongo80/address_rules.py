"""One address document per principal and per inherited role, IPv4 only."""

from dataclasses import replace
from ipaddress import IPv4Address, IPv4Network

from .client import ClientHistory
from .roles import Roles
from .secure import Access
from .terms import require
from .users import Users

LOCAL = "127.0.0.1"
SUBNET = "127.0.0.0/8"


def permits(documents, peer, server):
    endpoints = {"clientSource": IPv4Address(peer), "serverAddress": IPv4Address(server)}
    for restriction in documents:
        require(type(restriction) is dict and restriction and restriction.keys() <= endpoints.keys(),
                "one nonempty address document per source")
        for field, ranges in restriction.items():
            require(type(ranges) is list and ranges and all(type(r) is str for r in ranges),
                    "nonempty list of addresses or networks")
            networks = [IPv4Network(entry) for entry in ranges]
            if not any(endpoints[field] in network for network in networks):
                return False
    return True


def mark(steps, rule):
    step = steps[-1]
    steps[-1] = replace(step, rules=(*step.rules, rule))


def histories():
    role = Roles("endpoints")
    role.write("createRole", "viewer", roles=[], privileges=[role.resource("items", "find")],
               authenticationRestrictions=[{"serverAddress": [LOCAL]}])
    mark(role.steps, "address.role")
    role.info("viewer", showAuthenticationRestrictions=True, showPrivileges=True)
    role.write("updateRole", "viewer", roles=[], authenticationRestrictions=[{"clientSource": [SUBNET]}])
    mark(role.steps, "address.role")
    role.info("viewer", showAuthenticationRestrictions=True, showPrivileges=True)
    role.write("dropRole", "viewer")
    yield role.finish()

    user = Users("endpoints")
    user.create("viewer", authenticationRestrictions=[{"serverAddress": [SUBNET]}])
    mark(user.roles.steps, "address.user")
    user.info("viewer", showPrivileges=True, showAuthenticationRestrictions=True)
    for doc in ({"clientSource": [LOCAL]}, {"clientSource": [SUBNET], "serverAddress": [LOCAL]}):
        user.write("updateUser", "viewer", authenticationRestrictions=[doc])
        mark(user.roles.steps, "address.user")
        user.info("viewer", showPrivileges=True, showAuthenticationRestrictions=True)
    user.write("dropUser", "viewer")
    yield user.finish()


def permitted():
    a = Access()
    users, roles = a.accounts, a.accounts.roles
    a.bootstrap()
    a.administer(roles.write, "createRole", "view", roles=[], privileges=[roles.resource("reports", "find")],
                 authenticationRestrictions=[{"serverAddress": [LOCAL], "clientSource": [SUBNET]}])
    a.administer(users.create, "reader", roles=["view"],
                 authenticationRestrictions=[{"clientSource": [LOCAL], "serverAddress": [SUBNET]}])
    restrictions = [*users.catalog["reader"].addresses, *roles.catalog["view"].restrictions]
    require(len(restrictions) == 2 and permits(restrictions, LOCAL, LOCAL), "both restrictions admit loopback")
    a.connect("reader")
    mark(a.calls, "client.address_login")
    a.read()
    a.insert(1)
    a.read()
    return ClientHistory("driver-address_grants", tuple(a.calls), profile="secure")
