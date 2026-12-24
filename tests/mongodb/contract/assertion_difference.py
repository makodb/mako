"""Record only isolated, fully checked differences in public pool cases."""

from mongo80 import auth_monitor, lb_programs as lb, pool_events
from mongo80.terms import Violation, same_pattern


def require(condition, message):
    if not condition:
        raise ValueError(message)


class IsolatedDifference(Violation):
    """Issued only after a second comparison checked every other field."""

    def __init__(self, observation, message=""):
        super().__init__(message)
        self.observation = observation


def failed_paths(plan, observed):
    """Identify mismatched assertion sites without disclosing account data."""
    require(type(plan) is pool_events.Program, "expected a public pool observer")
    base = f"/tests/{plan.index}"
    if any(same_pattern(plan, lb.program(lb.CURSOR, i)) for i in (3, 5)):
        step, = plan.steps
        pos = len(step.expect["results"]) - 3
        commands = [op["name"] for op in step.request["operations"]]
        require(commands[pos:pos + 2] == ["assertNumberConnectionsCheckedOut", "close"]
                and step.expect["results"][pos].fields["connections"] == 1
                and same_pattern(observed, {"beforeClose": 0}), "invalid pre-close checkout difference")
        return [base + f"/operations/{pos}"]

    if same_pattern(plan, auth_monitor.program(auth_monitor.CHECKOUT)):
        events = plan.steps[0].expect["events"]
        order = (0, 2, 1)
    elif same_pattern(plan, lb.program(*lb.SECURE)):
        events, = plan.steps[0].expect["events"]
        order = (0, 2, 3, 1)
    else:
        raise ValueError("unreviewed assertion difference")
    names = [next(iter(e)) for e in events]
    require(len(set(names)) == len(order) == len(names)
            and same_pattern(observed, {"eventOrder": [names[i] for i in order]}),
            "invalid pool event order difference")
    group = base + "/expectEvents/0"
    # Sequence constraints have their own pointer in addition to each
    # positional member. Moving an event can change more than one site.
    return [group, *(group + f"/events/{i}" for i, source in enumerate(order) if i != source)]
