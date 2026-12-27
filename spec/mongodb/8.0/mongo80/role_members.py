"""Check role-array members and observe the public state after every attempt."""

from dataclasses import replace

from . import identity_option_pairs as identity, stable_client
from .client import ComparedCall
from .option_pairs import monitored
from .terms import Contains, History, SourceReview, ok, require


SUITE = "role-members"
PREFIX = "role_members_"
COMMANDS = tuple(cmd for cmd, opts in {**identity.ROLES, **identity.USERS}.items() if "roles" in opts)


def malformed_members(db):
    # The last list begins with a valid role. An error must leave the
    # original state intact even if the first element was well formed.
    for item in (1, {}, {"role": "base"}, {"db": db}, {"role": "", "db": db}, {"role": "base", "db": ""}):
        yield [item]
    yield ["base", 1]


def history(command, *, driver):
    space = ("member_c_" if driver else "member_w_") + command.lower()
    fixture = identity.role_case if command in identity.ROLES else identity.user_case
    *setup, failure, before, valid, after = fixture(space, command, "roles")
    require(valid.request["roles"] == ["base"] and failure.invalid_type == "roles", "single local role")
    db = valid.request["$db"]
    qualified = {"role": "base", "db": db}
    for roles in malformed_members(db):
        req = {**valid.request, "roles": roles}
        bad = replace(failure, rules=(*identity.WIRE, "declaration.role_member"), request=req, invalid_type=None)
        if (command == "revokeRolesFromRole" and len(roles) == 1 and type(roles[0]) is dict
                and set(roles[0]) == {"role", "db"} and "" in roles[0].values()):
            # A different interpretation resolves a complete pair of
            # strings as a role first, then discards an absent edge.
            bad = replace(bad, review=SourceReview("role.missing_edge", ok()))
        setup.extend((bad, before))
    control = replace(valid, request={**valid.request, "roles": [qualified]},
                      rules=(*valid.rules, "declaration.role_qualified"))
    return History(PREFIX + command, (*setup, control, after))


def independent(plan, index):
    # For existing accounts a prior usersInfo supplies the UUID binding.
    count = 2 * (1 + len(tuple(malformed_members("db"))))
    return index > len(plan.steps) - count


def calls(plan):
    client = monitored(plan, "client.role_members")
    steps = list(client.steps)
    for i, step in enumerate(plan.steps):
        if step.review:
            call = steps[i]
            events = stable_client.annotate(call, None).expect.fields["events"]
            result = Contains({"events": events, "success": True, "reply": step.review.expect}, ("error",))
            steps[i] = ComparedCall.alongside(call, "client.role_missing_edge", result)
    return replace(client, steps=tuple(steps))


def histories(*, driver):
    for command in COMMANDS:
        plan = history(command, driver=driver)
        yield calls(plan) if driver else plan
