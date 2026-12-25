"""Strict version one on the wire and through a configured C client."""

from dataclasses import replace

from . import operator_trials, stable, stable_client
from .client import Call, ClientHistory, ComparedCall
from .terms import Contains, Number, SourceReview, Step, require


CONFIG = {"version": "1", "strict": True}
ERROR = 323


def command(rule, db, body, expect, review=None):
    require(not set(body) & {"$db", *stable.API_KEYS}, "supply strict API declaration once")
    return Step((*operator_trials.WIRE, rule), {**body, **stable.STRICT, "$db": db}, expect, review=review)


def excluded(rule, db, body, *, ignored=None):
    failed = stable.error("api.strict")
    failed = Contains({**failed.fields, "code": ERROR}, ("cursor", "writeErrors", "writeConcernError"))
    review = SourceReview(*ignored) if ignored else None
    return command(rule, db, body, failed, review)


def monitored(plan, rule, second=None):
    require(plan.profile == "standalone", "standalone application commands")
    calls = [stable_client.configure(CONFIG)]
    for step in plan.steps:
        # The API is selected on the client. Copy no API options into
        # the application command. Check them on every started event.
        body = {k: v for k, v in step.request.items() if k not in stable.API_KEYS}
        require(dict(body, **stable.STRICT) == step.request and step.sequence is None,
                "strict v1 inline request")
        req, started = operator_trials.simple_command(replace(step, request=body), plan.profile)

        def result(reply):
            if reply.fields["ok"] == Number(0):
                require(type(reply.fields["code"]) is int, "specific error code")
                return operator_trials.server_failure(reply, started)
            return Contains({"events": [started], "success": True, "reply": reply}, ("error",))

        call = Call(("client.monitor", rule), step.command, req, result(step.expect))
        if step.review:
            require(second, "independent client interpretation")
            call = ComparedCall.alongside(call, second, result(step.review.expect))
        calls.append(stable_client.annotate(call, CONFIG))
    return ClientHistory("driver-" + plan.name, tuple(calls))
