"""Plain fields under an encrypted collection schema, with no key lookup."""

from copy import deepcopy
from dataclasses import replace

from . import collection_guards as guards
from . import encrypted_catalog as qe
from .model import Model
from .terms import Contains, Kind, Number, OneOf, SourceReview, Step, require

SUITE = "encrypted-crud"
VERBS = ("find", "aggregate", "count", "findAndModify", "insert", "update", "delete", "bulkWrite")


def envelope(namespace, options, variant):
    schema = {"schema": {namespace: options}}
    versions = {
        "default": schema,
        "explicit": {"type": 1, **schema, "crudProcessed": False},
        "missing": {"type": 1},
        "unknown": {**schema, "unknown": True},
        "type": {**schema, "crudProcessed": "false"},
    }
    return {"encryptionInformation": versions[variant]}


def fixture(label):
    c = qe.Catalog("crud_" + label)
    options = qe.encrypted(**qe.STATES)
    c.create(options)
    c.auxiliary()
    m = Model("qe_" + c.label, qe.RECORDS, c.db, profile="replica")
    m.steps.extend(c.steps)
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "score": 3}, {"_id": 2, "score": 4}]})
    return m, options


def operation(m, verb):
    require(verb in VERBS, "ordinary CRUD with encrypted metadata")
    if verb == "count":
        m.issue({"count": m.collection, "query": {"_id": 2}})
    elif verb == "findAndModify":
        m.issue({verb: m.collection, "query": {"_id": 1}, "update": {"$inc": {"score": 1}}, "new": False})
    else:
        guards.operation(m, verb)


def finish(m):
    guards.operation(m, "find")
    for name in (qe.ESC, qe.ECOC):
        query = {"find": name, "filter": {}, "$db": m.database}
        empty = qe.cursor([], m.database + "." + name)
        m.steps.append(Step((*qe.FRAME, "qe.empty"), query, empty))
    return m.finish()


def history(verb, variant):
    m, options = fixture(verb + "_" + variant)
    extra = envelope(m.database + "." + m.collection, options, variant)
    trial = deepcopy(m)
    operation(trial, verb)
    step = trial.steps[-1]
    request = dict(step.request)
    if verb == "bulkWrite":
        only, = request["nsInfo"]
        request["nsInfo"] = [{**only, **extra}]
    else:
        request.update(extra)
    rule = "qe.info_" + verb.lower()
    if variant in ("default", "explicit"):
        m = trial
        m.steps[-1] = replace(step, request=request, rules=(*step.rules, rule))
    else:
        rejection = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY, "code": Kind.INTEGER},
                             ("cursor", "writeErrors", "value"))
        m.steps.append(Step((*qe.FRAME, rule), request, rejection))
    return finish(m)


def restricted(label):
    m, options = fixture(label)
    ns = m.database + "." + m.collection
    extra = envelope(ns, options, "explicit")
    command_error = Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY, "code": Kind.INTEGER},
                             ("cursor", "value", "writeErrors"))
    expected = command_error
    if label in ("projection", "postimage"):
        opts = {"fields": {"score": 1}} if label == "projection" else {"new": True}
        cmd = {"findAndModify": m.collection, "query": {"_id": 1}, "update": {"$inc": {"score": 1}},
               **opts, **extra, "$db": m.database}
    elif label in ("multi_update", "multi_delete"):
        if label == "multi_update":
            op = {"q": {}, "u": {"$inc": {"score": 1}}, "multi": True}
            cmd = {"update": m.collection, "updates": [op], **extra, "$db": m.database}
        else:
            cmd = {"delete": m.collection, "deletes": [{"q": {}, "limit": 0}], **extra, "$db": m.database}
        error = Contains({"index": 0, "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
        expected = OneOf((command_error, Contains({"ok": Number(1), "writeErrors": [error], "n": 0},
                                                   ("writeConcernError",))))
    else:
        require(label == "namespaces", "known QE restriction")
        ops = [{"insert": i, "document": {"_id": 3}} for i in (0, 1)]
        cmd = {"bulkWrite": 1, "ops": ops, "nsInfo": [{"ns": ns, **extra}, {"ns": m.database + ".other"}],
               "$db": "admin"}
    if label == "multi_delete":
        # The supported-operations table describes the driver surface.
        # Independently check the wire grammar on two plain documents.
        m.issue({"delete": m.collection, "deletes": cmd["deletes"]})
        step = m.steps[-1]
        m.steps[-1] = replace(step, request=cmd, rules=(*step.rules, "qe.delete_raw"),
                              review=SourceReview("qe.delete_unsupported", expected))
    else:
        m.steps.append(Step((*qe.FRAME, "qe.restrict"), cmd, expected))
    if label == "namespaces":
        query = {"find": "other", "filter": {}, "$db": m.database}
        m.steps.append(Step((*qe.FRAME, "qe.unaffected"), query, qe.cursor([], m.database + ".other")))
    return finish(m)


def plaintext():
    m, _ = fixture("plaintext")
    invalid = {"insert": m.collection, "documents": [{"_id": 3, "private": "visible"}], "$db": m.database}
    item = Contains({"index": 0, "code": 121, "errmsg": Kind.NONEMPTY})
    failed = Contains({"ok": Number(1), "n": 0, "writeErrors": [item]}, ("writeConcernError",))
    m.steps.append(Step((*qe.FRAME, "qe.plaintext"), invalid, failed))
    guards.operation(m, "find")
    guards.operation(m, "insert")
    return finish(m)


def histories():
    for verb in VERBS:
        for variant in ("default", "explicit", "missing", "unknown", "type"):
            yield history(verb, variant)
    yield plaintext()
    for label in ("projection", "postimage", "multi_delete", "multi_update", "namespaces"):
        yield restricted(label)
