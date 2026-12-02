"""Array lookup across writes, variables, cursor batches and shared values."""
from itertools import product

from bson import BSON
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_lookup_cases import OPERATORS, TRUTH
from expression_quantile_cases import read_expression
from group_n_cases import traced


def expression(op, array='$v', needle='$a'):
    return {op: [array]} if op in TRUTH else {op: [needle, array] if op == '$in' else [array, needle]}


def expression_lookup_updates(addresses, client):
    cases = list(product(OPERATORS, ['$v', '$missing', None, [1], {'$divide': ['$n', 0]}], [False, True]))
    rows = [{'_id': 0, 'v': [1, 0, 1], 'a': 1, 'n': 1}, {'_id': 1, 'v': 1, 'a': 1, 'n': 1},
            {'_id': 2, 'v': None, 'a': 1, 'n': 1}, {'_id': 3, 'a': 1, 'n': 1}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_updates
            connection.drop_database(db.name)
            actual = []
            for op, value, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expression(op, value)}}], 'multi': multi}]}
                reply = db.command(command)
                result = {'n': reply['n'], 'nModified': reply['nModified'],
                          'errors': [(error['index'], error['code']) for error in reply.get('writeErrors', [])]}
                command['update'] = 'missing'
                reply = db.command(command)
                result['parseErrors'] = [(error['index'], error['code']) for error in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_variables(addresses, client):
    cases = list(product(OPERATORS, [[], [0, 1], None, 0], ['aggregate', 'projection', 'query'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0})
            actual = []
            for op, value, mode, bound_result in cases:
                expr = expression(op, '$$x', 1)
                variables = {'x': value}
                if bound_result: variables['r'] = expr
                actual.append(read_expression(db, '$$r' if bound_result else expr, mode, **{'let': variables}))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_composition(addresses, client):
    cases = list(product(OPERATORS, ['direct', 'rename', 'computed', 'literal'],
                         ['match', 'project', 'group'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'a': 1} for i, value in enumerate(
                                 [[], [0], [1], [0, 1, 1], None, 1])])
            actual = []
            for op, prefix, suffix, batch in cases:
                pipeline = []
                array = '$v'
                if prefix == 'rename':
                    pipeline = [{'$project': {'w': '$v', 'a': 1}}]; array = '$w'
                elif prefix == 'computed':
                    pipeline = [{'$set': {'v': {'$reverseArray': '$v'}}}]
                elif prefix == 'literal': array = [0, 1, 1]
                expr = expression(op, array)
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': expr, 'n': {'$sum': 1}}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_cursors(addresses, client):
    cases = list(product(['aggregate', 'projection'], [0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_lookup_cursors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': i} for i in range(6)])
            actual = []
            for mode, batch, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]; cursors = []; trace = []
                    for index, owner in enumerate(owners):
                        projection = {'_id': 1, 'r': {'$indexOfArray': ['$$x', '$a', 1]}}
                        variables = {'x': [0, 1, 2, 1, 4] if index == 0 else [4, 3, 2, 1, 0]}
                        command = ({'aggregate': 'rows', 'pipeline': [{'$sort': {'_id': 1}}, {'$project': projection}], 'cursor': {'batchSize': batch}}
                                   if mode == 'aggregate' else {'find': 'rows', 'projection': projection, 'sort': {'_id': 1}, 'batchSize': batch})
                        cursor = owner.command(command | {'let': variables})['cursor']; cursors.append(cursor)
                        trace.append((index, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']]))
                    trace.append(read_expression(db, {'$indexOfArray': [[], '$a']}, mode))
                    while any(cursor['id'] for cursor in cursors):
                        for index in ([1, 0] if reverse else [0, 1]):
                            if not cursors[index]['id']: continue
                            cursor = owners[index].command({'getMore': cursors[index]['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                            cursors[index] = cursor
                            trace.append((index, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['nextBatch']]))
                    actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_shared(addresses, client):
    cases = list(product(['object', 'array'], [5, 10, 20], OPERATORS, [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_lookup_shared
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x' * 1024})
            actual = []
            for kind, depth, op, bound in cases:
                if bound:
                    variables = {'x0': 'x' * 1024}
                    for i in range(depth):
                        value = '$$x'+str(i)
                        variables['x'+str(i+1)] = {'a': value, 'b': value} if kind == 'object' else [value, value]
                    value = '$$x'+str(depth)
                    expr = expression(op, [value, value], value)
                    pipeline = [{'$project': {'_id': 0, 'r': expr}}]
                    actual.append(traced(db, pipeline, **{'let': variables}))
                else:
                    value = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                    pipeline = [{'$replaceWith': {'v': value}} for _ in range(depth)]
                    pipeline += [{'$project': {'_id': 0, 'r': expression(op, ['$v', '$v'], '$v')}}]
                    actual.append(traced(db, pipeline))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_large_cache(addresses, client):
    cases = list(product([0, 1, 199999, 200000, -1], [0, 1, 200001, 400000], ['aggregate', 'projection']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_lookup_large_cache
            connection.drop_database(db.name)
            actual = []
            for needle, start, mode in cases:
                db.rows.replace_one({'_id': 0}, {'_id': 0, 'a': needle}, upsert=True)
                array = {'$concatArrays': [{'$range': [0, 200000]}, {'$range': [0, 200000]}]}
                actual.append(read_expression(db, {'$indexOfArray': [array, '$a', start]}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
