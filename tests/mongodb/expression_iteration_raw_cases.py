"""Legacy BSON input members, iteration arguments and local variable names."""
from itertools import product
from bson import BSON
from aggregate_cases import compare
from expression_iteration_cases import OPERATORS, MODES, ROW, iteration, observe
from expression_let_raw_cases import legacy


def expression_iteration_raw(addresses, client):
    cases = []
    for kind, op, mode in product(['undefined', 'symbol'], OPERATORS, MODES):
        for position in iteration(op)[op]: cases.append((kind, op, mode, position))
        if op == '$filter': cases.append((kind, op, mode, 'limit'))
        cases.append((kind, op, mode, 'array'))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_iteration_raw; connection.drop_database(db.name)
            actual = []
            for kind, op, mode, position in cases:
                value = None if kind == 'undefined' else 'x'
                db.rows.delete_many({})
                if position == 'array':
                    db.command({'insert': 'rows', 'documents': [legacy(ROW | {'v': [value]}, '0', kind)]})
                    expr = iteration(op)
                else:
                    db.rows.insert_one(ROW)
                    spec = iteration(op)[op]
                    spec[position] = value if position == 'as' else legacy({'$literal': value}, '$literal', kind)
                    expr = {op: legacy(spec, 'as', kind)} if position == 'as' else {op: spec}
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
