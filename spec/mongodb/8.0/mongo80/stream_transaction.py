"""Interleave a collection watch with private transaction statements."""

from copy import deepcopy
from dataclasses import replace

from .streams import Change, Stream
from .terms import require
from .transactions import Transactions


class TransactionStream(Stream):
    def __init__(self, name):
        super().__init__("transaction_" + name)
        self.tx = Transactions("stream_" + name)
        self.tx.committed[self.collection] = deepcopy(self.model.state)
        self.tx.versions[self.collection] = 1
        self.owner = self.tx.session()
        self.consumed = 0
        self.flush()

    def flush(self):
        self.model.steps.extend(self.tx.steps[self.consumed:])
        self.consumed = len(self.tx.steps)

    def quiet(self, rule):
        self.empty()
        step = self.model.steps.pop()
        self.model.steps.append(replace(step, rules=(*step.rules, rule)))

    def insert_pair(self, key, *, commit):
        require(self.handle and self.index == len(self.log), "drained collection watch")
        c = self.collection
        tx = self.tx
        require(self.model.state.data == tx.committed[c].data, "writers outside this schedule")
        tx.begin(self.owner, "snapshot")
        number = tx.pending[self.owner].number
        pending = []
        for k in (key, key + 1):
            row = {"_id": k, "v": k * 10}
            tx.issue({"insert": c, "documents": [row]}, self.owner)
            pending.append(Change("insert", k, None, row, transaction=(self.owner, number)))
            self.flush()
            self.quiet("stream.private")
        tx.end(self.owner, commit)
        self.flush()
        self.model.state = deepcopy(tx.committed[c])
        if commit:
            self.log.extend(pending)
        else:
            self.quiet("stream.abort")

    def finish(self):
        self.tx.finish()
        self.flush()
        return super().finish()


def histories():
    for resume in (True, False):
        m = TransactionStream("resume" if resume else "abort")
        m.open()
        if not resume:
            m.insert_pair(1, commit=False)
        m.insert_pair(1, commit=True)
        token, _ = m.next()
        if resume:
            m.close()
            m.open(resumeAfter=token)
        m.next()
        m.empty()
        m.insert_pair(3, commit=True)
        m.next()
        m.next()
        m.empty()
        m.close()
        yield m.finish()
