"""Quiescent repeated $sample experiment from the release regression."""

from dataclasses import replace

from .client import Client
from .model import Model
from .terms import SampleTrial, require


def population():
    return [SampleTrial.member(i) for i in range(SampleTrial.POPULATION)]


def request(size):
    return [{"$sample": {"size": size}}]


def project(call, ordinal, *, driver):
    predicate = SampleTrial(ordinal)
    fields = call.expect.fields
    if driver:
        previous = fields["rows"]
        updated = {**fields, "rows": predicate}
    else:
        cursor = fields["cursor"]
        previous = cursor.fields["firstBatch"]
        cursor = replace(cursor, fields={**cursor.fields, "firstBatch": predicate})
        updated = {**fields, "cursor": cursor}
    require(previous.count == predicate.count and previous.population == population(), "same eligible population")
    rule = ("client.sample_" if driver else "sample.") + ("reach" if predicate.final else "trial")
    return replace(call, rules=(*call.rules, rule), expect=replace(call.expect, fields=updated))


def expand(steps, *, driver):
    # Generate the fixed schedule without storing the population on
    # every step. No intermediate draw affects the following request.
    insert, one, full = steps
    return (insert, *(project(one, i, driver=driver) for i in range(1, SampleTrial.DRAWS + 1)),
            project(full, SampleTrial.DRAWS + 1, driver=driver))


def history():
    name = "sample_repeat_series"
    m = Model(name, name)
    m.issue({"insert": name, "documents": population()}, sequence="documents")
    m.issue({"aggregate": name, "pipeline": request(SampleTrial.SIZE), "cursor": {}})
    m.issue({"aggregate": name, "pipeline": request(SampleTrial.POPULATION), "cursor": {"batchSize": 1024}})
    plan = m.finish()
    return replace(plan, steps=expand(plan.steps, driver=False))


def client():
    c = Client("sample_repeat_series")
    c.insert(population(), many=True)
    c.aggregate(request(SampleTrial.SIZE))
    c.aggregate(request(SampleTrial.POPULATION), batchSize=1024)
    plan = c.finish()
    return replace(plan, steps=expand(plan.steps, driver=True))
