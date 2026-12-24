"""Negative type checks separate from any valid account inputs or login."""

from dataclasses import replace

from . import identity_option_pairs as identity, stable_client
from .operator_trials import WIRE
from .option_pairs import monitored
from .terms import Binary, History, require, same_pattern
from .users import Users


SUITE = "account-option-types"
PREFIX = "account_type_"
SCOPE = {"createUser": ("pwd",), "updateUser": ("pwd",), "usersInfo": ("showCredentials",)}
RULE = "option.account_type"


def empty_lookup(space, path):
    # No account ever exists in this database. Even a server accepting
    # an invalid switch cannot disclose credentials in the result.
    m = Users(space)
    m.info()
    m.info()
    m.info(showCredentials=False)
    identity.contrast(m.roles.steps, "usersInfo", path)
    m.info()
    return m.roles.steps


def history(command, *, driver):
    path, = SCOPE[command]
    space = ("empty_c_" if driver else "empty_w_") + command.lower()
    steps = empty_lookup(space, path) if command == "usersInfo" else identity.user_case(space, command, path)
    bad = steps[-4]
    require(bad.command == command and bad.invalid_type == path and bad.request[path] == Binary(b"wrong"),
            "one fixed non-string or non-boolean marker")
    steps[-4] = replace(bad, rules=(*WIRE, RULE))
    plan = History(PREFIX + command, tuple(steps))
    return monitored(plan, "client.account_option") if driver else plan


def reviewed(plan, layer, command):
    if command not in SCOPE or plan.profile != "standalone" or layer not in ("wire", "client"):
        return False
    expected = history(command, driver=layer == "client")
    if layer == "client":
        expected, = stable_client.ordinary([expected])
    return same_pattern(plan, expected)


def independent(plan, index):
    return identity.independent(plan, index)


def histories(*, driver):
    for command in SCOPE:
        yield history(command, driver=driver)
