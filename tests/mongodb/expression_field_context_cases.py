"""Field expressions in writes, variables, dependency rewrites and cursors."""
from itertools import product

from bson import BSON
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_field_cases import OPERATORS, ROW, field_expression
from expression_quantile_cases import read_expression
from group_n_cases import traced


def expression_field_updates(addresses, client):
    cases = list(product(OPERATORS, ['a', {'$literal': '$x'}, '$field'],
                         ['$v', '$$ROOT', '$missing'], ['$n', '$$REMOVE'], [False, True]))
    rows = [ROW | {'_id': i, 'v': v, 'r': 99} for i, v in enumerate([{'a': 1, 'b': 2}, None, 1, []])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_updates
            connection.drop_database(db.name)
            actual = []
            for op, field, operand, value, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': field_expression(op, field, operand, value)}}], 'multi': multi}]}
                reply = db.command(command)
                result = {'n': reply['n'], 'nModified': reply['nModified'],
                          'errors': [(error['index'], error['code']) for error in reply.get('writeErrors', [])]}
                command['update'] = 'missing'; reply = db.command(command)
                result['parseErrors'] = [(error['index'], error['code']) for error in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_variables(addresses, client):
    cases = list(product(OPERATORS, ['a', '$$key'], [{}, {'a': [1], 'b': 2}, None, [], 1],
                         ['aggregate', 'projection', 'query'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_variables
            connection.drop_database(db.name); db.rows.insert_one(ROW)
            actual = []
            for op, field, value, mode, bound in cases:
                variables = {'key': 'a', 'obj': value}
                expr = field_expression(op, field, '$$obj', {'$literal': [1, 2]})
                if bound: variables['result'] = expr
                actual.append(read_expression(db, '$$result' if bound else expr, mode, **{'let': variables}))
            for mode, expression in product(['aggregate', 'projection', 'query'], [{'$getField': 'a'},
                    {'$getField': {'$literal': 'a'}}, field_expression('$getField', 'a', '$$ROOT')]):
                actual.append(read_expression(db, expression, mode, **{'let': {'CURRENT': {'a': 42}}}))
            compare(actual, expected, cases + list(range(9))); expected = actual
            connection.drop_database(db.name)
    return len(cases)+9


def expression_field_composition(addresses, client):
    cases = list(product(OPERATORS, ['direct', 'rename', 'computed', 'literal'],
                         ['match', 'project', 'group'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_composition
            connection.drop_database(db.name)
            actual = []
            for op, prefix, suffix, batch in cases:
                db.rows.delete_many({}); db.rows.insert_many([ROW | {'_id': i, 'v': v} for i, v in enumerate([{}, {'a': 0}, {'a': [1]}, None, 1])])
                pipeline = []; operand = '$v'; value = '$n'; field = '$field' if op == '$getField' else 'a'
                if prefix == 'rename':
                    pipeline = [{'$project': {'w': '$v', 'm': '$n', 'name': '$field'}}]
                    operand = '$w'; value = '$m'; field = '$name' if op == '$getField' else 'a'
                elif prefix == 'computed': pipeline = [{'$set': {'v': field_expression('$setField', 'a', '$v', '$n')}}]
                elif prefix == 'literal': operand = {'$literal': {'a': 1, 'b': 2}}
                expr = field_expression(op, field, operand, value)
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': expr, 'n': {'$sum': 1}}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_cursors(addresses, client):
    cases = list(product(['aggregate', 'projection'], [0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_field_cursors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'field': 'a' if i % 2 else 'b', 'v': {'a': i, 'b': i+10}} for i in range(6)])
            actual = []
            for mode, batch, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]; cursors = []; trace = []
                    for index, owner in enumerate(owners):
                        getter = field_expression('$getField', '$field')
                        projection = {'_id': 1, 'r': field_expression('$setField', 'copy', '$$obj', getter)}
                        variables = {'obj': {'owner': index, 'copy': 99}}
                        command = ({'aggregate': 'rows', 'pipeline': [{'$sort': {'_id': 1}}, {'$project': projection}], 'cursor': {'batchSize': batch}}
                                   if mode == 'aggregate' else {'find': 'rows', 'projection': projection, 'sort': {'_id': 1}, 'batchSize': batch})
                        cursor = owner.command(command | {'let': variables})['cursor']; cursors.append(cursor)
                        trace.append((index, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']]))
                    trace.append(read_expression(db, field_expression('$getField', 'a'), mode))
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
