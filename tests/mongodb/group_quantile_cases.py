"""Median/percentile parsing, bounded compression, BSON and cursor lifetimes."""
from datetime import datetime, timezone
from itertools import permutations, product
import random
import struct

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.raw_bson import RawBSONDocument

from aggregate_cases import compare
from group_bson_cases import raw_grouped
from group_cases import grouped
from group_n_cases import group_n_cursors

OPERATORS = ['$median', '$percentile']
PROBABILITIES = [0., .001, .01, .1, .25, .49, .5, .51, .75, .9, .99, .999, 1.]


def quantile(operator, unused, output):
    spec = {'input': output, 'method': 'approximate'}
    if operator == '$percentile': spec['p'] = PROBABILITIES
    return {operator: spec}


def group_quantile_parser(addresses, client):
    specifications = []
    for operator in OPERATORS:
        good = quantile(operator, None, '$v')[operator]
        operands = [None, True, False, 1, 1.5, Int64(1), Decimal128('NaN'), 'x', [], [1], {},
                    {'input': '$v'}, {'method': 'approximate'}, {'p': [.5]}]
        specifications += [(operator, value, None) for value in operands]
        field_values = [None, True, 1, 1.5, 'approximate', 'discrete', 'continuous', '$v', [], {},
                        [.5], {'$size': 1}, {'$noSuch': 1}]
        for key, value in product(list(good) + ['unknown'], field_values):
            specifications.append((operator, good | {key: value}, None))
        for key in good:
            specifications.append((operator, {name: value for name, value in good.items() if name != key}, None))
        for names in permutations(['input', 'method', 'unknown']):
            for method in [None, 'approximate', 'bad', 1]:
                bad = {'input': {'$noSuch': 1}, 'method': method, 'unknown': 1}
                spec = {name: bad[name] for name in names}
                if operator == '$percentile': spec['p'] = ['bad']
                specifications.append((operator, spec, None))
        undefined = RawBSONDocument(BSON.encode(good | {'method': None}).replace(b'\x0amethod\0', b'\x06method\0'))
        specifications.append((operator, undefined, None))
    probabilities = [[], [0], [1], [.5], [.5, 0, 1, .5], [None], [True], ['.5'], [[]], [{}],
                     [-.1], [1.1], [float('nan')], [float('inf')], [float('-inf')],
                     [Decimal128('NaN')], [Decimal128('sNaN')], [Decimal128('0.5')],
                     [Decimal128('1.000000000000000000000000000000001')], [Decimal128('-1E-6176')],
                     '$v', '$$ROOT', '$$missing', '$$REMOVE', {'$literal': [.5]}, {'$cond': [True, [.5], ['bad']]},
                     {'$cond': [True, '$$REMOVE', [.5]]}, {'$ifNull': [None, '$$REMOVE']},
                     {'$size': 1}, {'$isNumber': 1}, {'$ifNull': [None, [0, 1]]}]
    specifications += [('$percentile', {'input': '$v', 'method': 'approximate', 'p': value}, None)
                       for value in probabilities]
    specifications += [('$percentile', {'input': '$v', 'method': 'approximate', 'p': '$$ps'}, {'ps': value})
                       for value in [[.5], [0, 1], None, .5, ['bad'], '$$REMOVE']]
    cases = list(product(specifications, ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_quantile_parser
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': 1}, {'_id': 1, 'v': 2}])
            db.create_collection('empty')
            actual = [grouped(db, [{'$group': {'_id': None, 'q': {operator: spec}}}], collection, batch,
                              **({'let': variables} if variables is not None else {}))
                      for (operator, spec, variables), collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def numeric_sequences():
    nan = [struct.unpack('<d', struct.pack('<Q', bits))[0] for bits in
           [0x7ff8000000000000, 0xfff8000000000000, 0x7ff8000000000001, 0x7ff0000000000001]]
    numbers = [Int64(-(2**63)), Int64(-(2**53)-1), -1e300, -1.5, -1, -0., 0, Int64(0),
               Decimal128('-0.00'), 5e-324, Decimal128('1E-6176'), 1, 1.1, Decimal128('1.1'),
               Int64(2**53+1), Int64(2**63-1), 1e300, Decimal128('9E+6111')]
    others = [None, True, False, '', '1', [], [1, 2, 3], {}, {'x': 1}, Binary(b'x'),
              ObjectId('0123456789abcdef01234567'), datetime(2000, 1, 1, tzinfo=timezone.utc),
              Timestamp(1, 2), Regex('x'), Code('x'), Code('x', {'v': 1}), MinKey(), MaxKey()]
    sequences = [[], [1], [1, 2], [1, 2, 3], [1, 2, 3, 4], list(range(100)),
                 numbers, others, numbers + others, nan, nan + numbers,
                 [Decimal128('NaN'), Decimal128('-NaN'), Decimal128('sNaN')],
                 [float('-inf')], [float('inf')], [float('-inf'), float('inf')],
                 [float('-inf'), 1, 2, float('inf')], [float('-inf')]*4 + [1, 2, float('inf')],
                 [-2, -1], [-1], [0.], [-0.], [5e-324], [-1e300, -1e299],
                 [-0., 0.]*50, [0., -0.]*50, [Decimal128('1.25'), Decimal128('2.75')]]
    return sequences


def group_quantile_values(addresses, client):
    sequences = numeric_sequences()
    cases = list(product(range(len(sequences)), [False, True], [None, '$k', {'k': '$k'}]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_quantile_values
            connection.drop_database(db.name)
            results = []
            for index, reverse, key in cases:
                db.rows.drop()
                values = list(reversed(sequences[index])) if reverse else sequences[index]
                if values:
                    db.rows.insert_many([{'_id': i, 'k': i % 3, 'v': value} for i, value in enumerate(values)])
                group = {'_id': key, 'count': {'$count': {}}}
                group.update({op[1:]: quantile(op, None, '$v') for op in OPERATORS})
                results.append(grouped(db, [{'$sort': {'_id': 1}}, {'$group': group}]))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_quantile_compression(addresses, client):
    cases = list(product([999, 1000, 1001, 1999, 2000, 2001, 5999, 6000, 6001, 11999, 12000, 12001, 30000],
                         ['ascending', 'descending', 'shuffled', 'repeated', 'nonlinear']))
    # Store each sequence in a column, so boundary checks can reuse one source
    # collection while preserving every input value and its insertion order.
    rows = [{'_id': i, 'ascending': i, 'repeated': i % 11} for i in range(30000)]
    for count, kind in cases:
        if kind in ['ascending', 'repeated']: continue
        values = list(range(count))
        if kind == 'descending': values.reverse()
        if kind == 'shuffled': random.Random(394).shuffle(values)
        if kind == 'nonlinear': values = [(value/count)**3 * 1e6 for value in values]
        for index, value in enumerate(values): rows[index][f'{kind}_{count}'] = value
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=300000) as connection:
            db = connection.group_quantile_compression
            connection.drop_database(db.name)
            db.rows.insert_many(rows)
            results = []
            for count, kind in cases:
                field = kind if kind in ['ascending', 'repeated'] else f'{kind}_{count}'
                group = {'_id': None, 'count': {'$count': {}}}
                group.update({op[1:]: quantile(op, None, '$'+field) for op in OPERATORS})
                results.append(grouped(db, [{'$sort': {'_id': 1}}, {'$limit': count}, {'$group': group}]))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_quantile_evaluation(addresses, client):
    inputs = ['$v', '$missing', '$$ROOT', ['$v'], {'$ifNull': ['$v', 0]}, {'$size': '$v'},
              {'$switch': {'branches': [{'case': '$ok', 'then': '$v'}]}},
              {'$cond': ['$ok', '$v', {'$size': '$v'}]}]
    prefixes = [[], [{'$set': {'unused': 1}}], [{'$project': {'v': 1, 'ok': 1}}],
                [{'$match': {'_id': {'$gte': 1}}}], [{'$unwind': '$v'}], [{'$limit': 1}]]
    cases = list(product(OPERATORS, inputs, prefixes, ['rows', 'empty', 'missing'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_quantile_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': [1, 2], 'ok': True}, {'_id': 1, 'v': 3, 'ok': False}, {'_id': 2}])
            db.create_collection('empty')
            actual = [grouped(db, prefix + [{'$group': {'_id': None, 'q': quantile(op, None, expression)}}],
                              collection, batch)
                      for op, expression, prefix, collection, batch in cases]
            # The quantile accumulator also selects classic behavior for its
            # siblings, including initializer validation before the first row.
            extra = []
            for op, capacity, collection, batch in product(OPERATORS, [0, '$missing', {'$isNumber': '$missing'}],
                                                           ['rows', 'empty', 'missing'], [0, 101]):
                pipeline = [{'$group': {'_id': None, 'q': quantile(op, None, '$v'),
                                       'n': {'$firstN': {'n': capacity, 'input': '$v'}}}}]
                actual.append(grouped(db, pipeline, collection, batch))
                extra.append((op, capacity, collection, batch))
            compare(actual, expected, cases + extra)
            expected = actual
            connection.drop_database(db.name)
    return len(cases) + len(extra)


def group_quantile_bson(addresses, client):
    raw = lambda document, old, new: RawBSONDocument(BSON.encode(document).replace(old, new))
    rows = [raw({'_id': 0, 'v': None}, b'\x0av\0', b'\x06v\0'),
            raw({'_id': 1, 'v': '1'}, b'\x02v\0', b'\x0ev\0'),
            {'_id': 2, 'v': None}, {'_id': 3}, {'_id': 4, 'v': -0.}, {'_id': 5, 'v': 0.},
            {'_id': 6, 'v': Decimal128('sNaN')}, {'_id': 7, 'v': 2}]
    cases = list(product([None, 0, 1, 2, 3, 4, 5, 6, 7], [None, '_id_', {'$natural': 1}], OPERATORS))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_quantile_bson
            connection.drop_database(db.name)
            db.rows.insert_many(rows)
            actual = []
            for source, hint, operator in cases:
                prefix = [] if source is None else [{'$match': {'_id': source}}]
                pipeline = prefix + [{'$sort': {'_id': 1}}, {'$group': {'_id': None, 'q': quantile(operator, None, '$v')}}]
                actual.append(raw_grouped(db, pipeline, hint))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def group_quantile_cursors(addresses, client):
    return group_n_cursors(addresses, client, operators=OPERATORS, make=quantile)
