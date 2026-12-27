"""Public C driver explicit operations for encrypted range fields.

Group independent read predicates only when their initial data agree.
Queries never mutate the two documents. Recheck their values at the end.
"""

from dataclasses import replace

from . import key_vault as v, qe_range as r, queryable as q
from .terms import Bind, Contains, Kind, Long, Ref, require


SETUP = "client.range_options"
INSERT = "client.range_insert"
EXPR = "client.range_expression"
FIND = "client.range_find"
AGG = "client.range_aggregate"
REJECT = "client.range_reject"
BOUND = "client.range_wrong_bound"
READ = "client.range_verify"


def explicit(method, rule=SETUP, **kwargs):
    return v.call(method, rule, clientSlot=1, **kwargs)


def configure(master):
    # Use the plain client for ClientEncryption, independently of the
    # encrypted application's cache and metadata lookups.
    for step in v.initialize(master):
        yield replace(step, rules=(SETUP,), request={**step.request, "clientSlot": 1})


def options(domain, *, precision=None):
    yield explicit("encrypt_opts_new")
    yield explicit("encrypt_opts_set_keyid", id=q.FIRST)
    yield explicit("encrypt_opts_set_algorithm", algorithm="Range")
    yield explicit("encrypt_opts_set_contention_factor", contention=Long(0))
    yield explicit("encrypt_range_opts_new")
    params = domain.options()
    if precision is not None:
        params["precision"] = precision
    for name, value in params.items():
        suffix = "trim_factor" if name == "trimFactor" else name
        yield explicit("encrypt_range_opts_set_" + suffix, **{name: value})
    yield explicit("encrypt_opts_set_range_opts")
    yield explicit("encrypt_range_opts_destroy")


def failure(method, *, rule=REJECT, **args):
    expected = Contains({"success": False, "events": [], "error": Kind.POSITIVE,
                         "clientEncryptionError": True}, ("value",))
    return replace(explicit(method, rule, **args), expect=expected)


def write(domain, position, *, initial=False, mapped=False):
    identifier = f"value{position}"
    query = q.lookup([q.FIRST])["command"].fields if initial else None
    yield explicit("encrypt", INSERT, value=domain.value(position), command=query,
                   expect={"value": Bind(identifier, Kind.ENCRYPTED)})
    doc = {**domain.doc(position), domain.path: Ref(identifier, Kind.ENCRYPTED)}
    yield replace(q.insert(doc, domain.fields(), remote=initial and not mapped), rules=(INSERT,))


def payload(expression, domain, prefix, term):
    """Preserve the field, operator, order and exact BSON of each opaque bound."""
    bounds = []
    for i, clause in enumerate(expression["$and"]):
        op, = clause[domain.path]
        bounds.append({domain.path: {op: term(f"{prefix}_{i}", Kind.ENCRYPTED)}})
    return {"$and": bounds}


def read(domain, mode, predicate, rows, *, initial=False, sorted_result=False, source=None):
    order = {"sort": {"_id": 1}} if sorted_result or len(rows) > 1 else {}
    if mode == "find":
        rule = FIND if predicate else READ
        api = "mongoc_collection_find_with_opts"
        request = {"filter": predicate, "opts": order}
        cmd = {"find": q.COLL, "filter": predicate, **order}
    else:
        require(mode == "aggregate" and predicate, "expected a range aggregation")
        rule = AGG
        api = "mongoc_collection_aggregate"
        stages = [{"$match": predicate}]
        if order:
            stages.append({"$sort": order["sort"]})
        request = {"pipeline": stages}
        cmd = {"aggregate": q.COLL, "pipeline": stages, "cursor": {}}
    if predicate:
        cmd["encryptionInformation"] = q.schema(domain.fields())
    events = [q.event(cmd)]
    if initial:
        events.extend((q.vault_metadata(), q.lookup([q.FIRST])))
    return q.call(source or rule, api, database=q.DB, collection=q.COLL, **request, events=events,
                  result={"rows": [Contains(row) for row in rows]})


def queries(domain, positions):
    """Evaluate both find and aggregation against the same unchanged pair."""
    yield explicit("encrypt_opts_set_query_type", queryType="range")
    first = True
    for i, case in enumerate(r.scenarios(domain)):
        if case.inputs != positions:
            continue
        for j, pred in enumerate(case.queries):
            expr = pred.expression(domain)
            if pred.error(domain):
                yield failure("encrypt_expression", expression=expr)
                continue
            prefix = f"bound{i}_{j}"
            yield explicit("encrypt_expression", EXPR, expression=expr,
                           expect={"value": payload(expr, domain, prefix, Bind)})
            yield read(domain, case.mode, payload(expr, domain, prefix, Ref), pred.select(domain, positions),
                       initial=first)
            first = False


def program(domain, inputs, *, edges=False):
    key, master, _ = q.fixtures(inputs)
    positions = (0, 200) if edges else (0, 1)
    require(not edges or domain.bounded, "no configured endpoints")
    steps = [q.plain(), *q.seed([key]), q.create(domain.fields()), *q.configure(master), *configure(master),
             *options(domain)]
    for n in positions:
        steps.extend(write(domain, n, initial=n == 0))
    if edges:
        steps.extend([failure("encrypt", value=domain.value(-1)), failure("encrypt", value=domain.value(201)),
                      failure("encrypt", value=domain.value(0, wrong=True))])
    else:
        steps.extend(queries(domain, positions))
    steps.extend([explicit("encrypt_opts_destroy"), explicit("destroy"),
                  read(domain, "find", {}, [domain.doc(n) for n in positions], initial=edges)])
    return q.finish("range-" + domain.name.lower() + ("-edges" if edges else ""), steps)


def wrong_bound(domain, inputs, *, field_case=False):
    """Only typed min/max identify the destination type in explicit Range options."""
    require(domain.bounded, "explicit range bound needs a declared endpoint type")
    wrong, = (p for case in r.scenarios(domain) for p in case.queries if p.wrong_type)
    key, master, _ = q.fixtures(inputs)
    local = {q.NAMESPACE: domain.fields()} if field_case else None
    steps = [q.plain(), *q.seed([key]), q.create(domain.fields()), *q.configure(master, local),
             *configure(master), *options(domain), *write(domain, 0, initial=True, mapped=field_case)]
    if field_case:
        steps.append(failure("encrypt", value=domain.value(0, wrong=True)))
    expr = r.Predicate(wrong.terms).expression(domain)
    steps.extend([
        explicit("encrypt_opts_set_query_type", queryType="range"),
        failure("encrypt_expression", rule=BOUND, expression={"$and": [wrong.filter(domain)]}),
        explicit("encrypt_expression", EXPR, expression=expr,
                 expect={"value": payload(expr, domain, "control", Bind)}),
        read(domain, "find", payload(expr, domain, "control", Ref), [domain.doc(0)],
             initial=True, sorted_result=field_case),
        explicit("encrypt_opts_destroy"), explicit("destroy"),
        read(domain, "find", {}, [domain.doc(0)]),
    ])
    return q.finish("field-range-wrong-type" if field_case else "range-bound-" + domain.name.lower(), steps)


def histories(inputs):
    programs = [program(domain, inputs, edges=edges) for domain in map(r.Domain, r.TYPES)
                for edges in (False, True) if not edges or domain.bounded]
    return programs + [wrong_bound(d, inputs) for d in map(r.Domain, r.TYPES) if d.bounded]
