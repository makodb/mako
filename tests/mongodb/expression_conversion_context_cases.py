"""Object conversion in writes, variables, cursor batches and shared values."""
from itertools import product

from bson import BSON
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_conversion_cases import OPERATORS
from expression_quantile_cases import read_expression
from group_n_cases import traced


def expression_conversion_updates(addresses, client):
    cases = list(product(OPERATORS, ['$v', '$missing', None, [], {'$divide': ['$n', 0]}], [False, True]))
    values = [{'a': [1]}, [['a', 1], ['a', 2]], None, 1]
    rows = [{'_id': i, 'v': value, 'n': 1} for i, value in enumerate(values)]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_updates
            connection.drop_database(db.name)
            actual = []
            for op, value, multi in cases:
                # Both formats start with a valid row so multi-write failures
                # verify that earlier successful writes remain committed.
                ordered = rows if op == '$objectToArray' else [rows[1], rows[0], *rows[2:]]
                # An unsorted write has no cross-server choice guarantee.
                # Give rows increasing identifiers in insertion order so both
                # existing scan strategies reach the same valid/error prefix.
                ordered = [row | {'_id': i} for i, row in enumerate(ordered)]
                db.rows.delete_many({}); db.rows.insert_many(ordered)
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': {op: [value]}}}], 'multi': multi}]}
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


def expression_conversion_variables(addresses, client):
    cases = list(product(OPERATORS, [{}, {'a': 1}, [], [['a', 1]], [{'v': 1, 'k': 'a'}], None, 0],
                         ['aggregate', 'projection', 'query'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0})
            actual = []
            for op, value, mode, bound_result in cases:
                expr = {op: ['$$x']}
                variables = {'x': value}
                if bound_result: variables['r'] = expr
                actual.append(read_expression(db, '$$r' if bound_result else expr, mode, **{'let': variables}))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_composition(addresses, client):
    cases = list(product(OPERATORS, ['direct', 'rename', 'computed', 'literal'],
                         ['match', 'project', 'group'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_composition
            connection.drop_database(db.name)
            actual = []
            for op, prefix, suffix, batch in cases:
                values = [{}, {'a': [1]}, None, 1] if op == '$objectToArray' else [[], [['a', 1], ['a', 2]], None, 1]
                db.rows.delete_many({}); db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(values)])
                pipeline = []; operand = '$v'
                if prefix == 'rename': pipeline = [{'$project': {'w': '$v'}}]; operand = '$w'
                elif prefix == 'computed':
                    other = '$arrayToObject' if op == '$objectToArray' else '$objectToArray'
                    pipeline = [{'$set': {'v': {other: [{op: ['$v']}]}}}]
                elif prefix == 'literal': operand = {'$literal': values[1]}
                expr = {op: [operand]}
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': expr, 'n': {'$sum': 1}}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_cursors(addresses, client):
    cases = list(product(['aggregate', 'projection'], [0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_conversion_cursors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': i} for i in range(6)])
            actual = []
            for mode, batch, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]; cursors = []; trace = []
                    for index, owner in enumerate(owners):
                        projection = {'_id': 1, 'r': {'$arrayToObject': [[['$$x', '$a'], ['b', '$a'], ['$$x', 9]]]}}
                        variables = {'x': 'a' if index == 0 else 'b'}
                        command = ({'aggregate': 'rows', 'pipeline': [{'$sort': {'_id': 1}}, {'$project': projection}], 'cursor': {'batchSize': batch}}
                                   if mode == 'aggregate' else {'find': 'rows', 'projection': projection, 'sort': {'_id': 1}, 'batchSize': batch})
                        cursor = owner.command(command | {'let': variables})['cursor']; cursors.append(cursor)
                        trace.append((index, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']]))
                    trace.append(read_expression(db, {'$objectToArray': {'x': '$a'}}, mode))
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
