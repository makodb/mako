"""Array sorting in writes, lexical scopes, query rewrites and driver cursors."""
from itertools import product
from bson import BSON
from pymongo.server_api import ServerApi
from aggregate_cases import compare
from expression_let_cases import local
from expression_iteration_cases import observe
from expression_quantile_cases import read_expression
from expression_sequence_cases import MODES
from expression_sort_array_cases import ROW
from group_n_cases import traced


def ordered(value='$v', spec=1):
    return {'$sortArray': {'input': value, 'sortBy': spec}}


def expression_sort_array_scopes(addresses, client):
    expressions = [
        local({'x': '$v'}, ordered('$$x')),
        local({'CURRENT': {'v': '$v'}}, ordered('$v')),
        {'$map': {'input': ['$v', [8, 1]], 'as': 'x', 'in': ordered('$$x', -1)}},
        {'$filter': {'input': ordered(), 'as': 'x', 'cond': {'$gt': ['$$x', 1]}}},
        {'$reduce': {'input': ordered(), 'initialValue': [], 'in': {'$concatArrays': ['$$value', ['$$this']]}}},
        ordered({'$zip': {'inputs': ['$v', [9, 8, 7]]}}, -1),
        ordered({'$setUnion': ['$v', [4, 2]]}, -1),
        ordered([{'a': '$n'}, {'a': '$missing'}, {'a': '$$REMOVE'}, {'a': None}], {'a': 1}),
        local({'x': [3, 2, 1]}, [ordered('$$x'), ordered('$$ROOT.v'), ordered('$$x', -1)]),
    ]
    cases = list(product(expressions, MODES)); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sort_array_scopes; connection.drop_database(db.name)
            db.rows.insert_one(ROW)
            actual = [observe(db, expr, mode) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sort_array_updates(addresses, client):
    expressions = [ordered(), ordered(spec=-1), ordered(None), ordered(1),
                   ordered([{'a': '$n'}, {'a': {'$divide': [1, '$n']}}], {'a': 1}),
                   ordered('$missing'), {'$size': ordered()}]
    cases = list(product(expressions, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sort_array_updates; connection.drop_database(db.name); actual = []
            for expr, multi, upsert in cases:
                db.rows.delete_many({}); db.missing.delete_many({})
                db.rows.insert_many([ROW | {'_id': i, 'n': n} for i, n in enumerate([2, 0, 1])])
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': multi}]}
                reply = db.command(command)
                result = {'n': reply['n'], 'nModified': reply['nModified'],
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                command['update'] = 'missing'; command['updates'][0].update(q={'_id': 99}, upsert=upsert)
                reply = db.command(command)
                result['missing'] = {'n': reply['n'], 'nModified': reply['nModified'],
                    'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])], 'upserted': reply.get('upserted', [])}
                actual.append((result, [BSON.encode(r).hex() for r in db.rows.find({}).sort('_id')],
                               [BSON.encode(r).hex() for r in db.missing.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sort_array_command_bindings(addresses, client):
    expressions = [ordered('$$outer'), ordered('$v'), ordered([3, 1, 2]),
                   ordered('$$REMOVE'), ordered([{'a': '$$outer'}, {'a': 1}], {'a': -1}),
                   local({'CURRENT': {'v': [4, 1, 3]}}, ordered('$v'))]
    cases = list(product(expressions, MODES[:3], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sort_array_command_bindings
            connection.drop_database(db.name); db.rows.insert_one(ROW); actual = []
            for expr, mode, declare in cases:
                variables = {'outer': [4, 1, 2]}
                if declare: variables['result'] = expr
                actual.append(read_expression(db, '$$result' if declare else expr, mode, let=variables))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sort_array_composition(addresses, client):
    cases = list(product(['direct', 'rename', 'computed', 'literal'], range(4), ['match', 'project', 'group'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sort_array_composition; connection.drop_database(db.name); actual = []
            for prefix, kind, suffix, batch in cases:
                db.rows.delete_many({}); db.rows.insert_many([ROW | {'_id': i, 'v': v} for i, v in enumerate([[], [0], [3, 1, 2], None, 1])])
                pipeline = []; operand = '$v'
                if prefix == 'rename': pipeline = [{'$project': {'w': '$v'}}]; operand = '$w'
                elif prefix == 'computed': pipeline = [{'$set': {'v': ordered()}}]
                elif prefix == 'literal': operand = {'$literal': [3, 1, 2]}
                expr = [ordered(operand), ordered(operand, -1), {'$size': ordered(operand)},
                        local({'x': operand}, ordered('$$x'))][kind]
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': expr, 'n': {'$sum': 1}}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sort_array_cursors(addresses, client):
    cases = list(product(['aggregate', 'projection'], [0, 1], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_sort_array_cursors; connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i} for i in range(6)]); actual = []
            for mode, batch, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]; cursors = []; trace = []
                    for index, owner in enumerate(owners):
                        expr = ordered(['$_id', '$$owner', {'$add': ['$_id', 1]}], -1)
                        projection = {'_id': 1, 'r': expr}
                        command = ({'aggregate': 'rows', 'pipeline': [{'$sort': {'_id': 1}}, {'$project': projection}], 'cursor': {'batchSize': batch}}
                                   if mode == 'aggregate' else {'find': 'rows', 'projection': projection, 'sort': {'_id': 1}, 'batchSize': batch})
                        cursor = owner.command(command | {'let': {'owner': 100*(index+1)}})['cursor']; cursors.append(cursor)
                        trace.append((index, bool(cursor['id']), [BSON.encode(r).hex() for r in cursor['firstBatch']]))
                    trace.append(read_expression(db, ordered([999, 1]), mode))
                    while any(cursor['id'] for cursor in cursors):
                        for index in ([1, 0] if reverse else [0, 1]):
                            if not cursors[index]['id']: continue
                            cursor = owners[index].command({'getMore': cursors[index]['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                            cursors[index] = cursor
                            trace.append((index, bool(cursor['id']), [BSON.encode(r).hex() for r in cursor['nextBatch']]))
                    actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
