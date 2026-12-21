"""Observe a full removal cycle with fixed dates and independent survivors."""

from dataclasses import replace

from . import clustered, index_cases
from .locks import admin
from .measurements import META, SPANS, batch
from .series_changes import MutableSeries
from .terms import DateInterval, History, Millis, Step, ok, require

SECONDS = 1_600_000_000
OLD = Millis(86_400_000)
FRESH = Millis(1_600_000_000_000)
WINDOW = DateInterval(OLD.value + (SECONDS + SPANS["seconds"]) * 1000, FRESH.value + SECONDS * 1000)
WAITS = {"retention.ordinary", "retention.series", "retention.clustered"}


def clock():
    return admin("retention.clock", {"hello": 1}, ok(localTime=WINDOW))


def watch(step, before, after, namespace, rule):
    require(rule in WAITS and step.command == "find" and len(before) == len(after) + 1,
            "one possible pending removal")
    return replace(step, rules=(*step.rules, rule), pending=batch(namespace, before), expect=batch(namespace, after))


def earliest(value):
    values = value if type(value) is list else [value]
    return min((v.value for v in values if type(v) is Millis), default=None)


def ordinary():
    docs = [{"_id": 1, "tag": [FRESH, OLD]}, {"_id": 2, "tag": FRESH},
            {"_id": 3, "tag": "1970-01-02"}, {"_id": 4}]
    m = index_cases.collection("retention", docs)
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    build = Step(("wire.body", "wire.frame", "retention.index"),
                 {"createIndexes": m.collection, "indexes": [{"key": {"tag": 1}, "name": "by_tag",
                  "expireAfterSeconds": SECONDS}], "$db": m.database}, ok())
    live = [d for d in docs if (stamp := earliest(d.get("tag"))) is None or stamp + SECONDS * 1000 >= WINDOW.high]
    waiting = watch(m.steps[-1], docs, live, m.database + "." + m.collection, "retention.ordinary")
    return [*m.steps, build], waiting


def date_keys():
    documents = [{"_id": OLD, "quantity": 10}, {"_id": FRESH, "quantity": 2}]
    control = clustered.Collection("retention_off")
    active = clustered.Collection("retention_on")
    for c, lifetime in ((control, None), (active, SECONDS)):
        c.create({**clustered.BASE, "name": "dated"}, lifetime=lifetime)
        c.insert(documents)
        c.indexes()
        c.read()
    setup = [*control.steps, *active.steps[:-1]]
    query = active.steps[-1]
    live = [r for r in documents if r["_id"].value + SECONDS * 1000 >= WINDOW.high]
    remove = watch(query, documents, live, clustered.DB + "." + active.name, "retention.clustered")
    survivors = replace(remove, rules=(*query.rules, "retention.control"), pending=None)
    retained = replace(control.steps[-1], rules=(*query.rules, "retention.control"))
    return setup, remove, survivors, retained


def schedule():
    # Separate namespaces share one private standalone and the same worker.
    control = MutableSeries("retained_control")
    control.create(META, expireAfterSeconds=SECONDS)
    control.lifetime("off")
    rows = [{"_id": 1, "meta": "a", "time": t} for t in (OLD, FRESH)]
    control.insert(rows)
    control.find()
    enabled = MutableSeries("retained_active")
    enabled.create(META)
    enabled.insert(rows)
    enabled.find()
    initial = enabled.steps[-1]
    enabled.lifetime(SECONDS)
    monitor = watch(initial, rows, rows[1:], enabled.cursor_namespace(), "retention.series")
    setup, dates = ordinary()
    keys, remove, survivors, pair = date_keys()
    retained = replace(control.steps[-1], rules=(*control.steps[-1].rules, "retention.off"))
    # The scheduler can run before the first poll. A second final read
    # rules out reappearance while waiting on the other namespace.
    final = replace(monitor, rules=initial.rules, pending=None)
    return History("retention_cycle", (clock(), *control.steps, *enabled.steps, *setup, *keys,
                                        monitor, dates, remove, final, survivors, pair, retained, clock()))
