"""Legacy BSON string tags and missing slots in string operations."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_let_raw_cases import legacy
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_string_cases import OPERATORS, expression


def expression_string_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], [False, True], OPERATORS, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_string_raw; connection.drop_database(db.name); actual = []
            previous = None
            for kind, literal, op, mode in cases:
                value = None if kind == 'undefined' else 'AbC\x00x'
                if kind != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                    previous = kind
                operand = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                actual.append(observe(db, expression(op, operand), mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
