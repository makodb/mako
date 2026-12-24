"""Authenticated standalone discovery observations with a separate setup client."""

from copy import deepcopy

import assertion_difference
from mongo80 import auth_monitor as model
from mongo80.terms import Violation, check, same_pattern
import auth_target
import pool_target


class ClosedBeforeClear(assertion_difference.IsolatedDifference):
    """A fixed diagnostic without a driver error, credential or account document."""


def verify(plan, observed):
    step, = plan.steps
    try:
        check(step.expect, observed, {}, "authenticated")
    except Violation:
        # Attribute the specific ordering mismatch only when all other
        # assertions, including the cleanup count and final data, hold.
        if step.rules == (model.ORDER,):
            events = [{k: {}} for k in (model.auth.CHECKOUT, model.CLOSED, model.CLEAR)]
            check({**step.expect, "events": events}, observed, {}, "authenticated")
            raise ClosedBeforeClear({"eventOrder": [next(iter(e)) for e in observed["events"]]}) from None
        raise


def protect_background_log(record):
    # The monitor's intentional background failure can include a traceback
    # and an entire command response. Never emit the exception document.
    if record.exc_info:
        record.exc_info = record.exc_text = None
        record.msg = "Private MongoDB monitor reported a background error (details withheld)"
        record.args = ()
    return True


class Recording(pool_target.Recording):
    def connection(self, name, event):
        # Only event names are specified for this observer.
        with self.changed:
            self.cmap.append({name: {}})
            self.changed.notify_all()

    def command(self, phase, event):
        if phase != "Started" or event.command_name in ("saslStart", "saslContinue"):
            return
        sent = {k: event.command[k] for k in ("insert", "documents") if k in event.command}
        with self.changed:
            self.commands.append({model.auth.START: {"command": sent, "databaseName": event.database_name,
                                                    "commandName": event.command_name}})
            self.changed.notify_all()

    def seen(self, key):
        if key == model.DESCRIPTION:
            return self.changes.count("Unknown")
        return len(self.events(key))


def exercise(client, log, req):
    from pymongo.errors import PyMongoError
    result = {"waited": []}
    if "rejected" in req:
        collection = client[req["database"]][req["collection"]]
        try:
            collection.insert_many(req["rejected"])
            result["rejected"] = False
        except PyMongoError:
            result["rejected"] = True
    for wait in req["waits"]:
        key, = wait
        log.wait(lambda: log.seen(key) >= 1, key)
        result["waited"].append(wait)
    if "recovered" in req:
        result["recovered"] = collection.insert_many(req["recovered"]).acknowledged
    with log.changed:
        if "recovered" in req:
            result.update(events=log.commands.copy(), unknown=log.seen(model.DESCRIPTION),
                          cleared=log.seen(model.CLEAR))
        elif "rejected" in req:
            result["events"] = log.events(*req["observe"])
    return result


def observe(port, trust, plan):
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    if not any(plan.name == p.name and same_pattern(plan, p) for p in model.histories()):
        raise ValueError("unregistered authenticated discovery")
    options = auth_target.settings(port, trust, single=True)
    req = deepcopy(plan.steps[0].request)
    log = Recording()
    try:
        auth_target.account(options)
        with MongoClient(**options) as admin:
            if "initial" in req:
                admin[req["database"]][req["collection"]].insert_many(req["initial"])
            try:
                enabled = admin.admin.command(req["control"])
                endpoint = {**options, **req["options"]}
                with MongoClient(**endpoint, event_listeners=pool_target.listeners(log, checkout=True)) as client:
                    observed = exercise(client, log, req)
            finally:
                disabled = admin.admin.command(req["disable"])
            if "database" in req:
                observed["after"] = list(admin[req["database"]][req["collection"]].find())
        return {"enabled": enabled.get("ok") == 1, "disabled": disabled.get("ok") == 1,
                "faults": int(disabled["count"]) - int(enabled["count"]), **observed}
    except PyMongoError as exc:
        raise Violation("authenticated discovery failed in " + type(exc).__name__) from None
