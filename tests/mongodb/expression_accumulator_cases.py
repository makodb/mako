"""Document-local reductions, array boundaries and optimizer behavior against 8.0."""
from itertools import product

from bson import BSON, Decimal128, Int64
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_quantile_cases import read_expression
from group_n_cases import traced
from group_cases import grouped
from group_stddev_cases import deviation_inputs

OPERATORS = ['$sum', '$avg', '$min', '$max', '$stdDevPop', '$stdDevSamp']


def decimal_payloads():
    return [Decimal128.from_bid(((sign << 127) | (31 << 122) | (signal << 121) | payload).to_bytes(16, 'little'))
            for sign, signal, payload in product([0, 1], [0, 1],
                                                 [1 << 59, (1 << 100)-1, 10**33-1, 10**33])]


def ordered_expression(db, expression, mode, batch):
    if mode == 'aggregate':
        return traced(db, [{'$sort': {'_id': 1}}, {'$project': {'_id': 1, 'r': expression}}], batch=batch)
    return read_expression(db, expression, mode, batch=batch, sort={'_id': 1})


def expression_accumulator_parser(addresses, client):
    operands = [None, True, 0, 1.5, 'x', [], [1], [1, 2], {}, {'x': 1},
                '$v', '$missing', '$$REMOVE', '$$UNKNOWN', '$',
                {'$literal': [1, 2]}, {'$size': 1}, {'$bad': 1},
                [1, {'$size': 1}], [{'$bad': 1}, {'$size': 1}],
                [{'$size': 1}, {'$bad': 1}], {'$cond': [True, 1, {'$size': 1}]}]
    cases = list(product(OPERATORS, operands, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing']))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_accumulator_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2]}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection)
                      for op, operand, mode, collection in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_accumulator_values(addresses, client):
    sequences = deviation_inputs()
    sequences += [[[1, 2], [3]], [None, None], ['b', 'a'], [{'x': 1}, {'x': 0}],
                  [1, Int64(1), 1., Decimal128('1.00')],
                  [Decimal128('1.00'), 1., Int64(1), 1]]
    # Decimal payloads above bit 59 survive conversion to a binary NaN.
    sequences += [[nan, 1] for nan in decimal_payloads()]
    operands = ['$v', ['$v'], ['$v', '$w'],
                [{'$arrayElemAt': ['$v', 0]}, 1, {'$arrayElemAt': ['$v', -1]}]]
    cases = list(product(OPERATORS, operands, ['aggregate', 'projection']))
    rows = [{'_id': i, 'v': value, 'w': list(reversed(value))} for i, value in enumerate(sequences)]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_accumulator_values
            connection.drop_database(db.name)
            db.rows.insert_many(rows)
            actual = [ordered_expression(db, {op: operand}, mode, batch=37) for op, operand, mode in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases) * len(rows)


def expression_accumulator_optimization(addresses, client):
    operands = ['$v', ['$v'], [1, '$v'], ['$v', 1], [1, '$v', Int64(1)],
                [1., '$v', Decimal128('1.00')], [None, '$v', None],
                [1e16, '$v', -1e16], [Int64(2**63-1), '$v', Int64(-2**63+1)],
                [{'$literal': [3, 1]}, '$v'], [{'$literal': [3, 1]}, '$v', None],
                ['$$REMOVE', '$v', '$$REMOVE'], [float('nan'), '$v', -float('nan')]]
    expressions = []
    for op in OPERATORS:
        expressions += [{op: operand} for operand in operands]
        expressions += [{op: [1, {op: ['$v', 2]}]},
                        {op: [1, {op: ['$v']}]},
                        {op: [{op: ['$v', Int64(1)]}, 1.]},
                        {op: [{op: [1e16, 1.]}, '$v', -1e16]},
                        {op: [1, {op: [{op: ['$v', 2]}, 3]}]}]
    cases = list(product(expressions, ['aggregate', 'projection', 'query']))
    values = [1, Int64(1), 1., Decimal128('1.00'), [3, 1], [None, 2], {}, None,
              float('nan'), -float('nan'), 1e16, 1, -1e16]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_accumulator_optimization
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(values)] + [{'_id': len(values)}])
            actual = [ordered_expression(db, expr, mode, batch=3) for expr, mode in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases) * (len(values)+1)


def expression_accumulator_evaluation(addresses, client):
    expressions = []
    for op, operand in product(OPERATORS, ['$v', {'$size': '$v'}, {'$size': 1},
                                          [{'$size': '$v'}, {'$arrayElemAt': [1, 0]}]]):
        value = {op: operand}
        expressions += [value, {'$cond': [True, 1, value]}, {'$ifNull': [1, value]}, {'$and': [False, value]}]
    cases = list(product(expressions, ['project', 'key', 'accumulator', 'prefix'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_accumulator_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': v, 's': total} for i, (v, total) in
                                 enumerate([([1, 2], 1e16), (3, 1), (None, -1e16)])])
            db.create_collection('empty')
            actual = []
            for expr, mode, collection, batch in cases:
                if mode == 'project': pipeline = [{'$project': {'r': expr}}]
                elif mode == 'key': pipeline = [{'$group': {'_id': expr, 's': {'$sum': '$s'}}}, {'$sort': {'_id': 1}}]
                elif mode == 'accumulator': pipeline = [{'$group': {'_id': None, 'r': {'$first': expr}, 's': {'$sum': '$s'}}}]
                else: pipeline = [{'$set': {'r': expr}}, {'$group': {'_id': None, 's': {'$sum': '$s'}}}]
                actual.append(traced(db, pipeline, collection, batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_accumulator_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        ['$v', ['$a', '$b'], '$missing', '$$REMOVE', {'$literal': [1, 2]}, {'$size': '$v'}, {'$size': 1}])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': [3, 1, 5], 'a': 4, 'b': 8}, {'_id': 1, 'v': 1}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_accumulator_updates
            connection.drop_database(db.name)
            actual = []
            for expr, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': multi}]})
                result = {**{key: reply[key] for key in ['n', 'nModified']},
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}]}]})
                result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_accumulator_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}],
                [{'$unset': 'v'}], [{'$unwind': {'path': '$v', 'preserveNullAndEmptyArrays': True}}]]
    cases = list(product(OPERATORS, prefixes, ['$v', '$x', ['$x'], ['$x', '$v']], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_accumulator_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': [11, 12]} for i, value in enumerate([[0, 1, 2], [3, 1], [8, 2], [], 1, None])])
            actual = []
            for op, prefix, operand, batch in cases:
                expr = {op: operand}
                pipeline = prefix + [{'$match': {'$expr': {'$ne': [expr, None]}}},
                                     {'$project': {'_id': 1, 'r': expr}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_accumulator_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [({op: '$$xs'}, {'xs': [1, 2, 3]}),
                  ('$$r', {'xs': [1, 2, 3], 'r': {op: '$$xs'}}),
                  ('$$r', {'r': {op: [1, 2, 3]}}),
                  ('$$r', {'r': {op: [1, '$v']}}),
                  ({'$percentile': {'input': '$v', 'p': [{op: [0, 1]}], 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_accumulator_variables
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': [i, i+1]} for i in range(3)])
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def group_deviation_payloads(addresses, client):
    cases = list(product(decimal_payloads(), ['$stdDevPop', '$stdDevSamp'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_deviation_payloads
            connection.drop_database(db.name)
            actual = []
            for value, op, classic in cases:
                db.rows.delete_many({})
                db.rows.insert_many([{'_id': 0, 'v': value}, {'_id': 1, 'v': 1}])
                prefix = [{'$set': {'unused': 1}}] if classic else []
                actual.append(grouped(db, prefix + [{'$group': {'_id': None, 'r': {op: '$v'}}}]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
