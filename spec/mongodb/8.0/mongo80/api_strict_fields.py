"""Strict version one on the wire and through a configured C client."""

from dataclasses import replace

from . import operator_trials, replica, stable, stable_client
from .client import Call, ClientHistory, ComparedCall
from .terms import Contains, Kind, Number, OneOf, SourceReview, Step, require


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
    return configured(plan, rule, CONFIG, second)


def configured(plan, rule, config, second=None):
    require(plan.profile in ("standalone", "replica", replica.ROUTER), "single endpoint application commands")
    direct = ("client.option_direct",) if plan.profile == "replica" else ()
    params = stable_client.api_fields(config).fields
    calls = [stable_client.configure(config)] if config is not None else []
    for step in plan.steps:
        # The API is selected on the client. Copy no API options into
        # the application command. Check them on every started event.
        body = {k: v for k, v in step.request.items() if k not in stable.API_KEYS}
        require(dict(body, **params) == step.request and step.sequence is None,
                "matched API settings on inline request")
        req, started = operator_trials.simple_command(replace(step, request=body), plan.profile)

        def result(reply):
            if type(reply) is OneOf:
                require(all(type(r) is Contains and r.fields.get("ok") == Number(1) for r in reply.choices),
                        "successful alternatives for a single event")
            elif reply.fields["ok"] == Number(0):
                if reply.fields["code"] is Kind.POSITIVE or type(reply.fields["code"]) is OneOf:
                    # The test requires failure without selecting a single number.
                    return operator_trials.server_failure(reply, started, binding="positiveCode" + str(len(calls)))
                require(type(reply.fields["code"]) is int, "specific error code")
                return operator_trials.server_failure(reply, started)
            return Contains({"events": [started], "success": True, "reply": reply}, ("error",))

        call = Call(("client.monitor", rule, *direct), step.command, req, result(step.expect))
        if step.review:
            require(second, "independent client interpretation")
            call = ComparedCall.alongside(call, second, result(step.review.expect))
        calls.append(stable_client.annotate(call, config))
    return ClientHistory("driver-" + plan.name, tuple(calls), profile=plan.profile)
