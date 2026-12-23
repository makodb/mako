"""Explicit range cases 1 through 8 of the C driver's prose test."""

from . import decimal128, qe_explicit as x, qe_range as r, queryable as q
from .terms import Bind, Kind, Ref


ROUND_TRIP = "client.range_round_trip"
PREDICATE = "client.range_prose"
REJECT = "client.range_invalid"
POSITIONS = (0, 6, 30, 200)


class Domain(r.Domain):
    # The C test writes the decimal values as integers but its collection
    # fixture spells the decimal schema limits with a trailing zero.
    def value(self, n, *, wrong=False):
        if wrong:
            return float(n) if self.name == "Int" else int(n)
        return decimal128.parse(str(n)) if self.bson == "decimal" else super().value(n)

    def fields(self):
        return r.Domain(self.name).fields()

    def doc(self, n, *, wrong=False):
        return {"_id": POSITIONS.index(n), self.path: self.value(n, wrong=wrong)}


def predicates(domain):
    cases = ((("$gte", 6), ("$lte", 200)), (("$gte", 0), ("$lte", 6)), (("$gt", 30),))
    yield x.explicit("encrypt_opts_set_query_type", queryType="range")
    for i, terms in enumerate(cases, 2):
        pred = r.Predicate(terms)
        expr = pred.expression(domain)
        prefix = f"prose{i}"
        yield x.explicit("encrypt_expression", PREDICATE, expression=expr,
                         expect={"value": x.payload(expr, domain, prefix, Bind)})
        yield x.read(domain, "find", x.payload(expr, domain, prefix, Ref), pred.select(domain, POSITIONS),
                     initial=i == 2, sorted_result=True, source=PREDICATE)

    def expr(value):
        return {"$and": [{"$lt": ["$" + domain.path, value]}]}

    yield x.explicit("encrypt_expression", PREDICATE, expression=expr(domain.value(30)),
                     expect={"value": expr(Bind("prose5", Kind.ENCRYPTED))})
    query = {"$expr": expr(Ref("prose5", Kind.ENCRYPTED))}
    rows = r.Predicate((("$lt", 30),)).select(domain, POSITIONS)
    yield x.read(domain, "find", query, rows, sorted_result=True, source=PREDICATE)


def program(domain, inputs):
    key, master, _ = q.fixtures(inputs)
    steps = [q.plain(), *q.seed([key]), q.create(domain.fields()), *q.configure(master), *x.configure(master),
             *x.options(domain)]
    for n in POSITIONS:
        steps.extend(x.write(domain, n, initial=n == 0))
    steps.extend([x.explicit("encrypt", ROUND_TRIP, value=domain.value(6), expect={"value": Bind("six", Kind.ENCRYPTED)}),
                  x.explicit("encrypt_opts_destroy"),
                  x.explicit("decrypt", ROUND_TRIP, value=Ref("six", Kind.ENCRYPTED), expect={"value": domain.value(6)}),
                  *x.options(domain), *predicates(domain), x.explicit("encrypt_opts_destroy")])
    if domain.bounded:
        steps.extend([*x.options(domain), x.failure("encrypt", value=domain.value(201), rule=REJECT),
                      x.failure("encrypt", value=domain.value(6, wrong=True), rule=REJECT),
                      x.explicit("encrypt_opts_destroy")])
    if not domain.fractional:
        steps.extend([*x.options(domain, precision=2), x.failure("encrypt", value=domain.value(6), rule=REJECT),
                      x.explicit("encrypt_opts_destroy")])
    steps.extend([x.explicit("destroy"), x.read(domain, "find", {}, [domain.doc(n) for n in POSITIONS], source=PREDICATE)])
    return q.finish("range-prose-" + domain.name.lower(), steps)


def histories(inputs):
    return [program(Domain(name), inputs) for name in r.TYPES]
