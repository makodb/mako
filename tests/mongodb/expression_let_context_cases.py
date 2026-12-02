"""Expression bindings in writes, command constants, rewrites and cursors."""
from itertools import product
from bson import BSON
from pymongo.server_api import ServerApi
from aggregate_cases import compare
from expression_let_cases import local, ROW
from expression_quantile_cases import read_expression
from group_n_cases import traced


def expression_let_updates(addresses, client):
    expressions = [local({'x': '$v'}, {'$add': ['$$x', 1]}), local({'x': '$v'}, '$$x.a'),
        local({'CURRENT': '$v'}, ['$a', '$$ROOT._id']), local({'x': '$v'}, '$$REMOVE'),
        local({'x': {'$divide': [1, '$n']}}, 1), local({'x': '$v'}, local({'x': '$$x'}, '$$x')),
        local({'x': '$$missing'}, 1), local({'x': 1, 'y': '$$x'}, '$$y')]
    cases = list(product(expressions, [False, True], [False, True]))
    rows = [ROW | {'_id': i, 'v': v, 'n': n, 'r': 99} for i, (v, n) in enumerate([(1, 2), (2, 1), (None, 0), ({'a': 4}, 2), ([], 1)])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_let_updates
            connection.drop_database(db.name); actual = []
            for expr, multi, upsert in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows); db.missing.drop()
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': multi}]}
                reply = db.command(command)
                result = {'n': reply['n'], 'nModified': reply['nModified'],
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                command['update'] = 'missing'; command['updates'][0].update(q={'_id': 99}, upsert=upsert)
                reply = db.command(command)
                result['missing'] = {'n': reply['n'], 'nModified': reply['nModified'],
                    'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])],
                    'upserted': reply.get('upserted', [])}
                actual.append((result, [BSON.encode(r).hex() for r in db.rows.find({}).sort('_id')],
                               [BSON.encode(r).hex() for r in db.missing.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_let_command_bindings(addresses, client):
    expressions = [local({'x': 1}, {'$add': ['$$x', 1]}), local({'x': '$n'}, 1),
        local({'x': {'$cond': [True, 1, '$n']}}, 1), local({'x': '$$outer'}, '$$x'),
        local({'CURRENT': {'a': 7}}, ['$a', '$$CURRENT.a']),
        local({'x': '$$outer'}, local({'x': {'$add': ['$$x', 1]}}, '$$x'))]
    cases = list(product(expressions, ['aggregate', 'projection', 'query'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_let_command_bindings
            connection.drop_database(db.name); db.rows.insert_one(ROW); actual = []
            for expr, mode, declare in cases:
                variables = {'outer': 3}
                if declare: variables['result'] = expr
                actual.append(read_expression(db, '$$result' if declare else expr, mode, let=variables))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_let_composition(addresses, client):
    cases = list(product(['direct', 'rename', 'computed', 'literal'], range(4), ['match', 'project', 'group'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_let_composition
            connection.drop_database(db.name); actual = []
            for prefix, kind, suffix, batch in cases:
                db.rows.delete_many({}); db.rows.insert_many([ROW | {'_id': i, 'v': v} for i, v in enumerate([{}, {'a': 0}, {'a': [1]}, None, 1])])
                pipeline = []; operand = '$v'
                if prefix == 'rename': pipeline = [{'$project': {'w': '$v'}}]; operand = '$w'
                elif prefix == 'computed': pipeline = [{'$set': {'v': local({'x': '$v'}, {'a': '$$x'})}}]
                elif prefix == 'literal': operand = {'$literal': {'a': 1}}
                expr = [local({'x': operand}, {'$isArray': '$$x'}), local({'CURRENT': operand}, '$a'),
                        local({'x': operand}, local({'x': '$$x'}, '$$x')),
                        local({'x': operand}, {'$ifNull': ['$$x', 1]})][kind]
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': expr, 'n': {'$sum': 1}}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_let_cursors(addresses, client):
    cases = list(product(['aggregate', 'projection'], [0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_let_cursors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': {'a': i}} for i in range(6)])
            actual = []
            for mode, batch, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]; cursors = []; trace = []
                    for index, owner in enumerate(owners):
                        expr = local({'x': {'$add': ['$_id', '$$owner']}},
                            ['$$x', local({'x': {'$add': ['$$x', 1]}}, '$$x'), '$$x',
                             local({'CURRENT': '$v'}, ['$a', '$$ROOT._id', '$$owner'])])
                        projection = {'_id': 1, 'r': expr}
                        command = ({'aggregate': 'rows', 'pipeline': [{'$sort': {'_id': 1}}, {'$project': projection}], 'cursor': {'batchSize': batch}}
                                   if mode == 'aggregate' else {'find': 'rows', 'projection': projection, 'sort': {'_id': 1}, 'batchSize': batch})
                        cursor = owner.command(command | {'let': {'owner': 100*(index+1)}})['cursor']; cursors.append(cursor)
                        trace.append((index, bool(cursor['id']), [BSON.encode(r).hex() for r in cursor['firstBatch']]))
                    trace.append(read_expression(db, local({'x': 999}, '$$x'), mode))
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
