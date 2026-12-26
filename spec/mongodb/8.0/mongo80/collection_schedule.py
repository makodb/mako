"""Paired raw and monitored C database commands on isolated collections."""

from . import stable_client
from .client import Call, ClientHistory, ComparedCall
from .operator_trials import server_failure, simple_command
from .terms import Contains, History, SourceReview, Step, ok


class CollectionSchedule:
    def __init__(self, family, table, label, driver):
        self.prefix = f"client.{family}_" if driver else family + "."
        self.driver = driver
        self.name = family + "_" + label
        self.table = table + ("c_" if driver else "w_") + label
        self.steps = []

    def issue(self, action, body, reply, alternate=None, *, error=False,
              comparison="independent", invalid_type=None):
        rule = self.prefix + action
        review = SourceReview(self.prefix + comparison, alternate) if alternate is not None else None
        step = Step(("wire.frame", "wire.body", rule), {**body, "$db": "contract"}, reply,
                    review=review, invalid_type=invalid_type)
        if not self.driver:
            self.steps.append(step)
            return
        request, started = simple_command(step, "standalone")

        def result(prediction):
            if error:
                return server_failure(prediction, started, binding=f"commandCode{len(self.steps)}")
            return Contains({"events": [started], "success": True, "reply": prediction}, ("error",))

        call = Call(("client.monitor", rule), step.command, request, result(reply))
        if review:
            call = ComparedCall.alongside(call, review.rule, result(review.expect))
        self.steps.append(stable_client.annotate(call, None))

    def load(self, docs):
        if docs:
            self.issue("setup", {"insert": self.table, "documents": docs}, ok(n=len(docs)))
        else:
            self.issue("setup", {"create": self.table}, ok())

    def index(self, key, *, sparse=False):
        name = "_".join(f"{f}_{v}" for f, v in key.items())
        spec = {"name": name, "key": key, **({"sparse": True} if sparse else {})}
        self.issue("setup", {"createIndexes": self.table, "indexes": [spec]}, ok())

    def finish(self):
        if self.driver:
            return ClientHistory("driver-" + self.name, tuple(self.steps))
        return History(self.name, tuple(self.steps))
