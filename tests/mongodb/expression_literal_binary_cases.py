"""Binary subtype validation in explicit and implicit expression constants."""
from itertools import product
import struct

from aggregate_cases import compare
from expression_quantile_cases import read_expression
from predicate_cases import raw_document


def expression_literal_binary_cases(addresses, client):
    values = [(0, 3), (2, 3), (3, 3), (3, 16), (4, 16), (5, 3), (5, 16),
              (7, 1), (8, 1), (9, 2), (128, 3), (255, 3)]
    expressions = []
    labels = []
    for (subtype, length), shape, wrapper, dead in product(values, ['scalar', 'array', 'object', 'scope'], ['implicit', '$literal', '$const'], [False, True]):
        content = b'\0'*length
        if subtype == 2: content = struct.pack('<i', length)+content
        payload = struct.pack('<i', len(content))+bytes([subtype])+content
        tag = 5
        if shape in ['array', 'object']:
            payload = raw_document(bytes([tag])+(b'0\0' if shape == 'array' else b'v\0')+payload).raw
            tag = 4 if shape == 'array' else 3
        elif shape == 'scope':
            scope = raw_document(bytes([tag])+b'v\0'+payload).raw
            code = b'return 1\0'
            payload = struct.pack('<ii', 8+len(code)+len(scope), len(code))+code+scope
            tag = 15
        if wrapper != 'implicit':
            payload = raw_document(bytes([tag])+wrapper.encode()+b'\0'+payload).raw
            tag = 3
        # Keep an implicit array as one argument to $type.
        if tag == 4:
            payload = raw_document(bytes([tag])+b'0\0'+payload).raw
        expr = raw_document(bytes([tag])+b'$type\0'+payload)
        if dead: expr = {'$cond': [True, 1, expr]}
        expressions.append(expr); labels.append((subtype, length, shape, wrapper, dead))
    cases = list(product(range(len(expressions)), ['aggregate', 'projection', 'query'], ['rows', 'empty'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_literal_binary
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0}); db.create_collection('empty')
            actual = [read_expression(db, expressions[index], mode, collection, batch)
                      for index, mode, collection, batch in cases]
            compare(actual, expected, [(labels[index], mode, collection, batch) for index, mode, collection, batch in cases])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
