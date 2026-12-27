"""libmongoc server API declaration, immutability and application events."""

from dataclasses import replace

from .client import Call, Client, ClientHistory, ComparedCall
from .histories import seed
from .query import fields
from .stable import API_KEYS
from .terms import Contains, IfPresent, Kind, require


def api_fields(config):
    if config is None:
        return Contains({}, API_KEYS)
    fields(config, ["version"], ["strict", "deprecationErrors"])
    require(config["version"] == "1", "only Stable API V1")
    params = {"apiVersion": config["version"]}
    for setting, key in (("strict", "apiStrict"), ("deprecationErrors", "apiDeprecationErrors")):
        if setting in config:
            require(type(config[setting]) is bool, "boolean API setting")
            params[key] = config[setting]
    return Contains(params, tuple(k for k in API_KEYS if k not in params))


def configure(config, repeated=False):
    api_fields(config)
    request = {"api": "mongoc_client_set_server_api", "serverApi": config}
    expected = {"events": [], "success": not repeated}
    if repeated:
        expected["error"] = Contains({"alreadySet": True, "message": Kind.NONEMPTY})
    rule = "client.api_fixed" if repeated else "client.api_config"
    return Call((rule,), None, request, Contains(expected, () if repeated else ("error",)))


def annotate_events(template, api):
    """Keep each prediction's own commands and apply the same version declaration."""
    events = []
    for item in template:
        event = item.pattern if type(item) is IfPresent else item
        cmd = event["command"]
        require(not set(cmd.fields).intersection(API_KEYS), "manual API fields require a separate rule")
        require(not set(cmd.absent).intersection(api.fields), "conflicting API declaration")
        absent = cmd.absent + tuple(k for k in api.absent if k not in cmd.absent)
        command = replace(cmd, fields={**cmd.fields, **api.fields}, absent=absent)
        annotated = {**event, "command": command}
        events.append(IfPresent(annotated) if type(item) is IfPresent else annotated)
    return events


def annotate(call, config):
    api = api_fields(config)
    expected = dict(call.expect.fields)
    if not expected["events"]:
        return call
    if "client.identity_redaction" in call.rules:
        require(config is None and call.command in ("createUser", "updateUser")
                and len(expected["events"]) == 1 and expected["events"][0]["command"] == {},
                "empty command body for a sensitive ordinary call")
        return call  # No API field can be observed in an empty event.
    events = annotate_events(expected["events"], api)
    expected["events"] = events
    if isinstance(call, ComparedCall) and call.review.expect.fields.get("events"):
        other = call.review.expect
        fields = {**other.fields, "events": annotate_events(other.fields["events"], api)}
        call = replace(call, review=replace(call.review, expect=replace(other, fields=fields)))
    rule = "client.api_declared" if config is not None else "client.api_omitted"
    rules = [*call.rules, rule]
    if config and any(type(e) is dict and e["name"] == "getMore" for e in events):
        rules.append("client.api_more")
    return replace(call, rules=tuple(rules), expect=replace(call.expect, fields=expected))


def ordinary(histories):
    for plan in histories:
        yield replace(plan, steps=tuple(annotate(call, None) for call in plan.steps))


def histories():
    declarations = [{}, {"strict": True}, {"deprecationErrors": True},
                    {"strict": False, "deprecationErrors": False},
                    {"strict": True, "deprecationErrors": True}]
    for i, flags in enumerate(declarations):
        config = {"version": "1", **flags}
        c = Client(f"api_{i}")
        c.insert(seed(), many=True)
        c.find({}, sort={"_id": 1}, batchSize=2)
        c.update({"_id": 2}, {"$inc": {"v": 2}})
        c.aggregate([{"$sort": {"_id": -1}}], batchSize=3)
        c.delete({"_id": 1})
        c.find({}, sort={"_id": 1})
        setup = [configure(config)]
        if i == 1:
            setup.append(configure({"version": "1", "strict": False}, repeated=True))
        calls = [annotate(call, config) for call in c.calls]
        yield ClientHistory("driver-" + c.name, tuple(setup + calls))
