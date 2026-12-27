"""Distinct values modulo the command or collection collation."""

from .atomic_client import AtomicClient
from .model import Model
from .terms import require


ENGLISH = {"locale": "en_US", "strength": 2}
FRENCH = {"locale": "fr", "strength": 1}
BINARY = {"locale": "simple"}
FORMS = ("explicit", "inherited", "french", "elements", "filtered")


def inputs(form):
    """Collection default, records, comparison options, optional filter."""
    require(form in FORMS, "unknown collation case")
    if form in ("explicit", "inherited"):
        records = [{"_id": 1, "word": "foo"}, {"_id": 2, "word": "FOO"}]
        return (ENGLISH if form == "inherited" else None, records,
                (None, ENGLISH, {**ENGLISH, "strength": 3}, BINARY), {"word": "foo"})
    modes = (None, FRENCH, {**FRENCH, "caseLevel": True}, {**FRENCH, "strength": 2},
             {**FRENCH, "strength": 2, "caseLevel": True}, {**FRENCH, "strength": 3}, BINARY)
    if form == "elements":
        rows = [{"_id": 1, "word": ["cafe", "café", "cafe", 3]},
                {"_id": 2, "word": ["CAFÉ", "tea", "TEA", 3]},
                {"_id": 3, "word": None}, {"_id": 4}, {"_id": 5, "word": []}]
        return FRENCH, rows, modes, {}
    words = ("café", "cafe", "CAFE", "CAFÉ", "café", "Tea", "tea", "Soup")
    rows = [{"_id": n, "word": word, "state": state} for n, (word, state) in
            enumerate(zip(words, ("ON", "on", "off", "ON", "on", "off", "On", "off"), strict=True))]
    return FRENCH, rows, modes, {"state": "on"} if form == "filtered" else {}


def plan(form, *, collection="words"):
    name = "distinct_" + form
    m = Model(name, collection, "catalog_" + name)
    default, rows, modes, selector = inputs(form)
    body = {"distinct": collection, "key": "word", "query": {}}
    if form == "explicit":
        m.issue({**body, "collation": ENGLISH})
    if default:
        m.issue({"create": collection, "collation": default})
    m.issue({"insert": collection, "documents": rows})
    for indexed in (False, True):
        if indexed:
            index = {"name": "word_1", "key": {"word": 1}}
            if not default:
                index["collation"] = ENGLISH
            m.issue({"createIndexes": collection, "indexes": [index]})
        for mode in modes:
            options = {"collation": mode} if mode else {}
            m.issue({**body, **options})
            if selector:
                m.issue({**body, "query": selector, **options})
                m.issue({**body, "key": "_id", "query": selector, **options})
    return m.finish()


def histories():
    return [plan(form) for form in FORMS]


def client(form):
    """Pass collation in opts, separately from the distinct command."""
    c = AtomicClient("distinct_" + form)
    # The source model isolates catalog changes by database. The C
    # fixture gives every case a unique collection under contract.
    for step in plan(form, collection=c.collection).steps:
        command = dict(step.request)
        command.pop("$db")
        if step.command == "insert":
            c.insert(command["documents"], many=True)
        elif step.command in ("create", "createIndexes"):
            c.call("write_command_with_opts", {"command": command}, ("client.write_command",),
                   [command], reply=step.expect)
        else:
            require(step.command == "distinct", "read a set of values")
            opts = {"collation": command.pop("collation")} if "collation" in command else {}
            c.call("read_command_with_opts", {"command": command, "opts": opts},
                   ("client.distinct_collation",), [{**command, **opts}],
                   absent=() if opts else ("collation",), reply=step.expect)
    return c.finish()


def clients():
    return [client(form) for form in FORMS]
