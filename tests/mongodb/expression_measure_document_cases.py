"""BSON sizes of stored and constructed documents containing mixed BSON types."""
from itertools import product

from bson import Code, Int64
from bson.codec_options import DatetimeConversion
from aggregate_cases import compare
from expression_math_cases import DateDatabase, group_math
from expression_measure_cases import VALUES
from expression_quantile_cases import read_expression


def expression_measure_documents(addresses, client):
    documents = [{'k': value, 'a': [value, {'n': value}]} for value in VALUES]
    documents += [{'array': list(range(size))} for size in [0, 9, 10, 99, 100]]
    documents += [{'é': Code('return 1', {'value': Int64(1)})}, {'': {}}]
    cases = list(product(range(len(documents)), ['field', 'wrap', 'root'], ['aggregate', 'literal', 'group', 'classic']))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_measure_documents)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, shape, mode in cases:
                row = {'_id': 0, 'v': documents[index]}
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [row], 'bypassEmptyTsReplacement': True})
                    previous = index
                if mode == 'literal':
                    value = documents[index] if shape == 'field' else {'a': documents[index]} if shape == 'wrap' else row
                    expr = {'$bsonSize': {'$literal': value}}
                else:
                    value = '$v' if shape == 'field' else {'a': '$v'} if shape == 'wrap' else '$$ROOT'
                    expr = {'$bsonSize': value}
                actual.append(group_math(db, expr, mode == 'classic', 'first') if mode in ['group', 'classic']
                              else read_expression(db, expr))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
