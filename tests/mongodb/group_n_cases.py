"""Bounded first/last accumulators, group-key initializers and error timing."""
from itertools import product
from bson import BSON, Decimal128, Int64
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from group_cases import grouped, numeric_inputs

OPERATORS = ['$firstN', '$lastN']


def n_accumulator(operator, n, value):
    return {operator: {'n': n, 'input': value}}


def traced(db, pipeline, collection='rows', batch=101, **options):
    trace, phase = [], 'aggregate'
    try:
        cursor = db.command({'aggregate': collection, 'pipeline': pipeline,
                             'cursor': {'batchSize': batch}, **options})['cursor']
        trace.append((phase, bool(cursor['id']), sorted(BSON.encode(v).hex() for v in cursor['firstBatch'])))
        while cursor['id']:
            phase = 'getMore'
            cursor = db.command({'getMore': cursor['id'], 'collection': collection,
                                 'batchSize': max(batch, 1)})['cursor']
            trace.append((phase, bool(cursor['id']), sorted(BSON.encode(v).hex() for v in cursor['nextBatch'])))
    except OperationFailure as error:
        trace.append((phase, 'error', error.code, error.details.get('codeName')))
    return trace


def group_n_parser(addresses, client, operators=OPERATORS):
    operands = [None, False, 1, 'x', [], [1], {}, {'input': '$v'}, {'n': 2},
                {'other': 1}, {'input': '$v', 'n': 2, 'other': 1},
                {'n': '$$UNKNOWN', 'input': '$v'}, {'n': 2, 'input': '$$UNKNOWN'},
                {'n': 0, 'input': {'$size': 1}}, {'n': {'$size': 1}, 'input': '$v'},
                {'n': 2, 'input': '$v'}, {'n': 2, 'input': []}]
    cases = list(product(operators, operands, [False, True], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_parser
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i} for i in range(3)])
            db.create_collection('empty')
            results = [traced(db, ([{'$set': {'unused': 1}}] if classic else []) +
                             [{'$group': {'_id': None, 'n': {op: operand}}}], collection, batch)
                       for op, operand, classic, collection, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def initializer_values():
    return [0, 1, 2, -1, Int64(2**63-1), Int64(-2**63), None, True, False, 'x', [], {},
            1., 2.5, -0., float('nan'), float('inf'), -float('inf'), float(2**63),
            Decimal128('2'), Decimal128('2.5'), Decimal128('NaN'), Decimal128('Infinity'),
            Decimal128('9223372036854775808'), Decimal128('9223372036854775807'),
            Decimal128('9223372036854775807.1'), Decimal128('9223372036854775807.5'),
            Decimal128('1.000000000000000000000000000000001'),
            Decimal128('1.999999999999999999999999999999999'),
            Decimal128('9007199254740993.1'), Decimal128('9007199254740993'),
            Decimal128('1E-6176'), Decimal128('-1E-6176')]


def group_n_initializers(addresses, client, operators=OPERATORS, make=n_accumulator):
    cases = list(product(operators, initializer_values(), [False, True], [False, True],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_initializers
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i} for i in range(3)])
            db.create_collection('empty')
            results = []
            for op, n, dynamic, classic, collection, batch in cases:
                key = {'n': {'$literal': n}} if dynamic else None
                pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [
                    {'$group': {'_id': key, 'n': make(op, '$n' if dynamic else n, '$v')}}]
                results.append(traced(db, pipeline, collection, batch))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_roots(addresses, client, operators=OPERATORS, make=n_accumulator):
    keys = [None, '$k', '$obj', {'$literal': {'k': 2}}, {'k': '$k'},
            {'k': '$k', 'm': '$missing'}, {'n': '$k'}, {}, [2]]
    expressions = ['$k', '$n', '$_id', '$$ROOT', '$$CURRENT', '$$ROOT.k', '$missing', '$$REMOVE',
                   {'$ifNull': ['$k', 2]}, {'$ifNull': [2, '$$ROOT']}, {'$isNumber': '$$ROOT'},
                   {'$cond': [{'$eq': ['$missing', '$missing']}, 2, '$$ROOT']},
                   {'$cond': [{'$eq': ['$missing', '$missing']}, '$$ROOT', 2]}, {'$size': '$$ROOT'}]
    cases = list(product(operators, keys, expressions, [False, True], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_roots
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i, 'k': 2, 'obj': {'k': 2}} for i in range(3)])
            results = [traced(db, ([{'$set': {'unused': 1}}] if classic else []) +
                              [{'$group': {'_id': key, 'n': make(op, n, '$v')}}], batch=batch)
                       for op, key, n, classic, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_values(addresses, client, operators=OPERATORS, make=n_accumulator):
    cases = numeric_inputs()
    cases += [[{'a': 1}, [2], None, {'b': [3]}, []], [None, None, None]]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_values
            connection.drop_database(db.name)
            results, labels = [], []
            for values in cases:
                db.rows.drop()
                if values:
                    db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(values)] + [{'_id': len(values)}])
                for op, n, classic in product(operators, [1, 2, 5, 100, Int64(2**63-1)], [False, True]):
                    pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                        {'$group': {'_id': None, 'n': make(op, n, '$v')}}]
                    results.append(grouped(db, pipeline))
                    labels.append((op, n, classic, values))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_n_evaluation(addresses, client, operators=OPERATORS, make=n_accumulator):
    expressions = ['$v', '$missing', '$$REMOVE', '$$ROOT', {'$size': '$v'},
                   {'$ifNull': ['$missing', 9]}, {'$literal': [1, 2]}]
    prefixes = [[], [{'$skip': 10}], [{'$match': {'_id': {'$lt': 0}}}],
                [{'$group': {'_id': None, 'v': {'$mergeObjects': 1}}}],
                [{'$group': {'_id': None, 'v': {'$mergeObjects': 1}}}, {'$sort': {'_id': 1}}]]
    cases = list(product(operators, [0, 1, 2, '$missing'], expressions, prefixes, [False, True], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': [1]}, {'_id': 1, 'v': 1}, {'_id': 2, 'v': [1, 2]}])
            results = [traced(db, prefix + ([{'$set': {'unused': 1}}] if classic else []) + [
                        {'$group': {'_id': None, 'n': make(op, n, expression)}}], batch=batch)
                       for op, n, expression, prefix, classic, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_bson(addresses, client, operators=OPERATORS, make=n_accumulator):
    from bson.raw_bson import RawBSONDocument
    from group_bson_cases import raw_grouped
    def raw(document, old, new):
        return RawBSONDocument(BSON.encode(document).replace(old, new))
    sources = [raw({'_id': 0, 'v': None}, b'\x0av\0', b'\x06v\0'), {'_id': 1},
               raw({'_id': 2, 'v': 'x'}, b'\x02v\0', b'\x0ev\0'), {'_id': 3, 'v': None},
               raw({'_id': 4, 'v': {'a': 'x'}}, b'\x02a\0', b'\x0ea\0')]
    cases = list(product(operators, [1, 3, 100], [False, True], ['$v', '$$ROOT']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_bson
            connection.drop_database(db.name)
            db.rows.insert_many(sources)
            results = [raw_grouped(db, [{'$sort': {'_id': 1}}] +
                       ([{'$set': {'unused': 1}}] if classic else []) +
                       [{'$group': {'_id': None, 'n': make(op, n, expression)}}], None)
                       for op, n, classic, expression in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_memory(addresses, client, operators=OPERATORS, make=n_accumulator):
    cases = list(product(operators, [4, 140], [False, True], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_memory
            connection.drop_database(db.name)
            for start in range(0, 140, 10):
                db.rows.insert_many([{'_id': i, 'v': str(i) + 'x' * (800 * 1024)} for i in range(start, start+10)])
            results = []
            for op, n, classic, disk in cases:
                pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [
                    {'$group': {'_id': None, 'n': make(op, n, '$v')}},
                    {'$project': {'_id': 0, 'size': {'$size': '$n'}}}]
                results.append(grouped(db, pipeline, allowDiskUse=disk))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_cursors(addresses, client, operators=OPERATORS, make=n_accumulator):
    cases = list(product(['plain', 'trial', 'transformed-trial'], [0, 1],
                         ['update', 'dropindex', 'delete', 'dropcollection'], operators))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_cursors
            connection.drop_database(db.name)
            results = []
            for mode, first, action, operator in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [1, 10], 'b': i, 'k': i % 3, 'v': 1} for i in range(240)])
                db.rows.create_index([('a', 1), ('b', -1)], name='candidate')
                pipeline = [] if mode == 'plain' else [{'$match': {'a': {'$lt': 2, '$gt': 8}}}]
                if mode == 'transformed-trial': pipeline.append({'$set': {'v': {'$ifNull': ['$v', 0]}}})
                pipeline += [{'$group': {'_id': '$k', 'n': make(operator, 3, '$v')}}, {'$sort': {'_id': 1}}]
                cursor = db.command({'aggregate': 'rows', 'pipeline': pipeline, 'hint': 'candidate',
                                     'cursor': {'batchSize': first}})['cursor']
                trace = [(bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']])]
                if action == 'update': db.rows.update_many({}, {'$set': {'v': 2}})
                elif action == 'delete': db.rows.delete_many({})
                elif action == 'dropcollection': db.rows.drop()
                else: db.rows.drop_index('candidate')
                try:
                    while cursor['id']:
                        cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                        trace.append((bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['nextBatch']]))
                except OperationFailure as error:
                    trace.append(('error', error.code, error.details.get('codeName')))
                results.append(trace)
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)



def group_n_dynamic(addresses, client, operators=OPERATORS, make=n_accumulator):
    from group_execution_cases import execution_expressions
    expressions = execution_expressions() + [
        {'$ifNull': ['$missing', 0]}, {'$cond': [{'$eq': ['$k', 2]}, 0, 1]},
        {'$isNumber': '$k'}, {'$eq': ['$k', 2]}, {'$cmp': ['$k', 2]},
        {'$cond': ['$$ROOT', 2, 3]}, {'$cond': [{'$isNumber': '$$ROOT'}, 2, 3]},
        {'$cond': [{'$eq': ['$$ROOT', None]}, 2, 3]},
        {'$cond': [{'$eq': ['$$ROOT', '$$ROOT']}, 2, 3]},
        {'$ifNull': ['$$ROOT', 2]}, {'$ifNull': ['$$ROOT.k', 2]},
        {'$cmp': ['$$ROOT', None]}, {'$ifNull': [{'$isNumber': '$k'}, 2]}]
    for value in [None, True, False, 'x', [], {}, [2], {'k': 2}, 2, 0]:
        expressions += [{'$cond': [{'$eq': ['$missing', '$missing']}, {'$literal': value}, 2]},
                        {'$ifNull': ['$missing', {'$literal': value}]}]
    cases = list(product(operators, expressions, [None, {'k': '$k', 'x': '$x', 'a': '$a'}], [False, True], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_dynamic
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i, 'k': 2, 'x': 1, 'a': [1, 2]} for i in range(3)])
            results = [traced(db, ([{'$set': {'unused': 1}}] if classic else []) +
                              [{'$group': {'_id': key, 'n': make(op, n, '$v')}}], batch=batch)
                       for op, n, key, classic, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_keys(addresses, client, operators=OPERATORS, make=n_accumulator):
    keys = [{'n': 1}, {'n': 1.0}, {'n': Decimal128('1')}, {'n': True}, {'n': 'x'},
            {'n': [1]}, {'n': {'x': 1}}, {'n': {'x': True}}, {'n': {'$literal': 2}},
            {'bad.name': 1}, {'$bad': 1}, {'a': 1, 'b': {'$bad': 1}},
            {'a': {'$bad': 1}, 'b': 1}, {'a': {'bad.name': 1}}]
    cases = list(product(operators, keys, [False, True], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_keys
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i} for i in range(3)])
            db.create_collection('empty')
            results = [traced(db, ([{'$set': {'unused': 1}}] if classic else []) +
                              [{'$group': {'_id': key, 'n': make(op, 2, '$v')}}], collection, batch)
                       for op, key, classic, collection, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_n_expression_fields(addresses, client):
    names = ['', 'a.b', '.a', 'a.', 'a..b', '$$bad', '$bad', '$ref', '$id', '$db',
             '$sortKey', '$recordId', '$searchScore', '$searchSortValues', 'good']
    cases = list(product(names, ['key', 'input', 'n'], [False, True], [False, True], ['rows', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_expression_fields
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i} for i in range(3)])
            results = []
            for name, role, literal, classic, collection, batch in cases:
                value = {'first': 1, name: 2}
                if literal: value = {'$literal': value}
                key = {'outer': value} if role == 'key' else None
                n = value if role == 'n' else 2
                expression = value if role == 'input' else '$v'
                pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [
                    {'$group': {'_id': key, 'n': {'$firstN': {'n': n, 'input': expression}}}}]
                results.append(traced(db, pipeline, collection, batch))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
