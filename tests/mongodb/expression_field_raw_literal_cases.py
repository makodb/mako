"""Legacy BSON values in literal field names, inputs and assigned values."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_field_cases import OPERATORS, ROW
from expression_sequence_cases import MODES, observe


def expression_field_raw_literals(addresses, client):
    cases = list(product(['undefined', 'symbol'], ['field', 'input', 'value'], OPERATORS, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_raw_literals
            connection.drop_database(db.name); db.rows.insert_one(ROW)
            actual = []
            for kind, position, op, mode in cases:
                raw = BSON.encode({'$literal': None if kind == 'undefined' else 'a'})
                old, new = (b'\x0a', b'\x06') if kind == 'undefined' else (b'\x02', b'\x0e')
                literal = RawBSONDocument(raw.replace(old+b'$literal\0', new+b'$literal\0'))
                body = {'field': 'a', 'input': '$v'}
                if op == '$setField': body['value'] = '$n'
                body[position] = literal
                actual.append(observe(db, {op: body}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
