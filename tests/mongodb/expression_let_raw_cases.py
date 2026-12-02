"""Legacy BSON tags survive local bindings from both documents and literals."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_let_cases import local
from expression_sequence_cases import MODES, observe


def legacy(document, key, kind):
    old, new = (b'\x0a', b'\x06') if kind == 'undefined' else (b'\x02', b'\x0e')
    name = key.encode() + b'\0'
    return RawBSONDocument(BSON.encode(document).replace(old + name, new + name))


def expression_let_raw(addresses, client):
    bodies = ['$$x', ['$$x', '$$x'], {'$type': '$$x'}, '$$x.a',
              local({'y': '$$x'}, '$$y'), {'$cond': ['$$x', '$$x', None]},
              {'$ifNull': ['$$x', 1]}]
    cases = list(product(['undefined', 'symbol'], [False, True], bodies, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_let_raw
            connection.drop_database(db.name)
            actual, previous = [], None
            for kind, literal, body, mode in cases:
                value = None if kind == 'undefined' else 'a'
                if kind != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                    previous = kind
                operand = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                actual.append(observe(db, local({'x': operand}, body), mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
