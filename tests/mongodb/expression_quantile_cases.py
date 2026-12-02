"""Exact percentile expressions across commands, optimization and cursor lifetimes."""
from itertools import permutations, product
import random
import struct

from bson import BSON, Decimal128, Int64
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from group_quantile_cases import numeric_sequences
from group_n_cases import traced

PROBABILITIES = [0, .001, .1, .25, .5, .75, .9, .999, 1]
OPERATORS = ['$median', '$percentile']


def quantile(operator, value='$v', probabilities=PROBABILITIES):
    spec = {'input': value, 'method': 'approximate'}
    if operator == '$percentile': spec['p'] = probabilities
    return {operator: spec}


def read_expression(db, expression, mode='aggregate', collection='rows', batch=101, **options):
    if mode == 'aggregate':
        return traced(db, [{'$project': {'_id': 1, 'r': expression}}], collection, batch, **options)
    command = {'find': collection, 'batchSize': batch, **options}
    if mode == 'projection': command['projection'] = {'_id': 1, 'r': expression}
    else: command.update(filter={'$expr': expression}, projection={'_id': 1})
    trace, phase = [], 'find'
    try:
        cursor = db.command(command)['cursor']
        trace.append((phase, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']]))
        while cursor['id']:
            phase = 'getMore'
            cursor = db.command({'getMore': cursor['id'], 'collection': collection,
                                 'batchSize': max(batch, 1)})['cursor']
            trace.append((phase, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['nextBatch']]))
    except OperationFailure as error:
        trace.append((phase, 'error', error.code, error.details.get('codeName')))
    return trace


def parser_specs():
    result = []
    for op in OPERATORS:
        good = quantile(op)[op]
        operands = [None, True, 1, 1.5, Int64(1), 'x', [], [1], {}, {'input': '$v'},
                    {'method': 'approximate'}, {'p': [.5]}]
        result += [{op: operand} for operand in operands]
        for field, value in product(list(good)+['unknown'],
                [None, True, 1, 'approximate', 'discrete', 'continuous', [], [.5], {},
                 {'$size': 1}, {'$bad': 1}]):
            result.append({op: good | {field: value}})
        for order in permutations(['input', 'method', 'unknown']):
            fields = {'input': {'$bad': 1}, 'method': None, 'unknown': 1}
            result.append({op: {name: fields[name] for name in order}})
    for ps in [[], [None], [True], ['.5'], [-.1], [1.1], [float('nan')], [float('inf')],
               [Decimal128('NaN')], [Decimal128('-1E-6176')],
               [Decimal128('1.000000000000000000000000000000001')], '$v', '$$ROOT', '$$REMOVE',
               '$$unknown', {'$literal': [.5]}, {'$cond': [True, [.5], ['bad']]},
               {'$cond': [True, '$$REMOVE', [.5]]}, {'$size': 1}]:
        for value in ['$v', {'$size': 1}, {'$bad': 1}]: result.append(quantile('$percentile', value, ps))
    return result


def expression_quantile_parser(addresses, client):
    cases = list(product(parser_specs(), ['aggregate', 'projection', 'query'], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2]})
            db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch)
                      for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_quantile_values(addresses, client):
    sequences = numeric_sequences()+[None, True, 1, 2.5, 'x', {}, [[1, 2], 3], [1, [2, 3], 4],
        float('nan'), -float('nan'), float('inf'), float('-inf'), -0., Decimal128('NaN'), Decimal128('-NaN')]
    cases = list(product(OPERATORS, ['aggregate', 'projection', 'query'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_quantile_values
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(sequences)]+[{'_id': len(sequences)}])
            results = [read_expression(db, quantile(op, {'$ifNull': ['$v', []]} if wrapped else '$v'), mode, batch=3)
                       for op, mode, wrapped in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases) * (len(sequences)+1)


def expression_quantile_selection(addresses, client):
    inputs = []
    for count, pattern in product([2, 3, 4, 5, 16, 17, 32, 100, 257],
                                 ['zero', 'negativefirst', 'positivefirst', 'reverse', 'middle']):
        values = [-0. if i % 2 else 0. for i in range(count)]
        if pattern == 'negativefirst': values = [-1.] + values
        if pattern == 'positivefirst': values = [1.] + values
        if pattern == 'reverse': values = [1.] + values + [-1.]
        if pattern == 'middle': values = [-0., 1.] + values + [-1., 0.]
        inputs.append((count, pattern, values))
    for count, pattern in product([1000, 3000, 10000, 30000],
                                 ['ascending', 'descending', 'organpipe', 'shuffled', 'alternating', 'plateau']):
        values = list(range(count))
        if pattern == 'descending': values.reverse()
        if pattern == 'organpipe': values = [min(i, count-i) for i in values]
        if pattern == 'shuffled': random.Random(74).shuffle(values)
        if pattern == 'alternating': values = [i//2 if i%2==0 else count-i//2 for i in values]
        if pattern == 'plateau': values = [i%7 for i in values]
        inputs.append((count, pattern, values))
    lists = [[.5], [0, 1], [1, 0], [.25, .5, .75], [.75, .5, .25], [.5]*20, [.5]*21,
             [i/20 for i in range(21)], list(reversed([i/20 for i in range(21)]))]
    cases = list(product(range(len(inputs)), lists))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_selection
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': values} for i, (_, _, values) in enumerate(inputs)])
            actual = []
            for index, ps in cases:
                expression = quantile('$percentile', '$v', ps)
                result = traced(db, [{'$match': {'_id': index}}, {'$project': {'_id': 0, 'r': expression}}])
                actual.append(result)
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_quantile_updates(addresses, client):
    expressions = [quantile(op, value) for op,value in product(OPERATORS,
        ['$v', ['$a', '$b'], '$missing', '$$REMOVE', {'$literal': [1, 2]}, {'$size': '$v'}])]
    expressions += parser_specs()
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': [3, 1, 5], 'a': 4, 'b': 8}, {'_id': 1, 'v': 1}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_updates
            connection.drop_database(db.name)
            results = []
            for expr, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                try:
                    result = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': multi}]})
                    result = {**{key: result[key] for key in ['n', 'nModified']},
                              'errors': [(e['index'], e['code']) for e in result.get('writeErrors', [])]}
                except OperationFailure as error: result = ('error', error.code)
                else:
                    # Statement errors stay in the write reply; retain their code and index.
                    reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}]}]})
                    result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                results.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def expression_quantile_evaluation(addresses, client):
    expressions = []
    for op, value in product(OPERATORS, ['$v', [0, 1, 2], {'$size': '$v'}, {'$size': 1}, '$$ROOT']):
        q = quantile(op, value)
        expressions += [q, {'$cond': [True, 1, q]}, {'$cond': [False, q, 1]},
                        {'$ifNull': [1, q]}, {'$and': [False, q]}, {'$or': [True, q]}]
    cases = list(product(expressions, ['project', 'key', 'accumulator', 'prefix'], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 's': total}
                                 for i, (value, total) in enumerate([([1, 2], 1e16), (3, 1), (None, -1e16)])])
            db.create_collection('empty')
            actual = []
            for expr, mode, collection, batch in cases:
                if mode == 'project': pipeline = [{'$project': {'r': expr}}]
                elif mode == 'key': pipeline = [{'$group': {'_id': expr, 's': {'$sum': '$s'}}}]
                elif mode == 'accumulator': pipeline = [{'$group': {'_id': None, 'r': {'$first': expr}, 's': {'$sum': '$s'}}}]
                else: pipeline = [{'$set': {'r': expr}}, {'$group': {'_id': None, 's': {'$sum': '$s'}}}]
                if mode == 'key': pipeline.append({'$sort': {'_id': 1}})
                actual.append(traced(db, pipeline, collection, batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_quantile_variables(addresses, client):
    specifications = []
    for op in OPERATORS:
        q = quantile(op, '$$xs', '$$ps')
        for values in [[1, 2, 3], [], None, '$$REMOVE', '$v', {'$cond': [True, [1, 2], '$v']}]:
            specifications.append((q, {'xs': values, 'ps': [1, .5, 0, .5]}))
        for value in [[0, .5, 1], '$v', {'$cond': [True, [0, .5, 1], '$v']}]:
            specifications.append(('$$result', {'result': quantile(op, value)}))
    specifications += [(quantile('$percentile', '$v', quantile('$percentile', [0, .5, 1])), {}),
                       (quantile('$percentile', '$v', quantile('$median', [0, .5, 1])), {})]
    cases = list(product(specifications, [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_quantile_variables
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': [i, i+1]} for i in range(4)])
            actual = [read_expression(db, expr, batch=batch, **{'let': variables})
                      for (expr, variables), batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_quantile_scalar_bson(addresses, client):
    payloads = [0, 1, 2**59-1, 2**59, 2**64-1, 2**100-1, 10**33-1, 10**33, 2**110-1]
    payloads += [(1<<shift)|(1<<59) for shift in range(110, 121)]
    values = [Decimal128.from_bid(((sign<<127)|(0x1f<<122)|(signal<<121)|payload).to_bytes(16, 'little'))
              for sign, signal, payload in product([0, 1], [0, 1], payloads)]
    values += [struct.unpack('<d', struct.pack('<Q', bits))[0] for bits in
               [0x7ff0000000000001, 0xfff0000000000001, 0x7ff8000000000123, 0xfff8000000000123]]
    cases = list(product(OPERATORS, ['aggregate', 'projection'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_scalar_bson
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(values)])
            actual = [read_expression(db, quantile(op, ['$v'] if array else '$v'), mode, batch=13)
                      for op, mode, array in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)*len(values)


def expression_quantile_large_arrays(addresses, client):
    inputs = [list(range(500000)), list(reversed(range(500000)))]
    inputs += [[-0., 0.]*250000]
    probabilities = [[.5], PROBABILITIES, [i/20 for i in range(21)]]
    cases = list(product(range(len(inputs)), probabilities))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=300000) as connection:
            db = connection.expression_quantile_large_arrays
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(inputs)])
            actual = [traced(db, [{'$match': {'_id': i}}, {'$project': {'r': quantile('$percentile', '$v', ps)}}])
                      for i, ps in cases]
            # A large expression result may be reduced before BSON serialization.
            actual.append(traced(db, [{'$match': {'_id': 0}}, {'$project': {'n': {'$size':
                          quantile('$percentile', '$v', [0]*100000)}}}]))
            compare(actual, expected, cases+['large percentile list reduced to size'])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)+1


def expression_quantile_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}],
                [{'$unset': 'v'}], [{'$unwind': {'path': '$v', 'preserveNullAndEmptyArrays': True}}]]
    cases = list(product(OPERATORS, prefixes, ['$v', '$x', '$$ROOT.v'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate([[0, 1, 2], [3, 1], [8, 2], [], 1, None])])
            actual = []
            for op, prefix, field, batch in cases:
                expression = quantile(op, field)
                pipeline = prefix + [{'$match': {'$expr': {'$ne': [expression, None]}}},
                                     {'$project': {'_id': 1, 'r': expression}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_quantile_renames(addresses, client):
    prefixes = [[{'$set': {'x': '$v'}}], [{'$project': {'x': '$v'}}],
                [{'$set': {'y': '$v'}}, {'$set': {'x': '$y'}}]]
    cases = list(product(OPERATORS, ['$x', ['$x'], '$x.a', ['$x.a'], {'$ifNull': ['$x', 1]}],
                         prefixes, ['$eq', '$ne'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_quantile_renames
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': 1}, {'_id': 1, 'v': 2, 'x': 1},
                {'_id': 2, 'v': 1, 'x': 2}, {'_id': 3, 'v': {'a': 1}, 'x': {'a': 2}},
                {'_id': 4, 'v': {'a': 2}, 'x': {'a': 1}}])
            actual = []
            for op, value, prefix, comparison, batch in cases:
                expr = quantile(op, value, [.5])
                target = [1.] if op == '$percentile' else 1.
                pipeline = prefix + [{'$match': {'$expr': {comparison: [expr, target]}}},
                                     {'$project': {'r': expr}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
