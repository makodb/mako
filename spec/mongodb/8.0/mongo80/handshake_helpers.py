"""Independent public driver witness for the handshake environment tables."""

from . import handshake_env as model
from .driver_helpers import Program
from .pool_events import Check
from .terms import Distance


SUITE = "handshake-helpers"
PROVIDER = "client.helper_environment"
PRIORITY = "client.helper_environment_priority"
AGENT = "client.helper_agent"
RULES = (PROVIDER, PRIORITY, AGENT)


def histories():
    programs = []
    for n, p in enumerate((*model.histories(), *model.agent_histories())):
        call, = p.steps
        variables = dict(p.variables)
        rule = (AGENT if model.AGENT in call.rules or model.UNSET in call.rules
                else PRIORITY if "VERCEL" in variables and model.AWS in variables else PROVIDER)
        # Keep only the public environment predicate. The C serializer
        # and C command event predictions apply to a different witness.
        required = call.expect.fields["initialHandshake"][0].fields["environment"]
        metadata = {"environment": required, "clientBytes": Distance(5, 512)}
        expect = {"hello": True, "initialHandshake": [metadata, metadata]}
        step = Check("hello", {"variables": variables, "command": {"hello": 1}}, (rule,), expect)
        programs.append(Program("helper_" + p.name, (step,), "standalone", SUITE, n))
    return programs
