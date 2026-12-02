"""Strict API context reaches every command that parses these expressions."""
from itertools import product
from bson import BSON
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from expression_iteration_cases import iteration


def expression_iteration_api_commands(addresses, client):
    modes = ['find_projection', 'find_query', 'aggregate_project', 'aggregate_match', 'count',
             'update_query', 'update_pipeline', 'delete_query', 'find_let', 'aggregate_let']
    cases = list(product(modes, [False, True], ['direct', 'unused']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_iteration_api_commands; connection.drop_database(db.name)
            actual = []
            for mode, strict, shape in cases:
                db.rows.delete_many({}); db.rows.insert_many([{'_id': i, 'v': [i, i+1]} for i in range(3)])
                expr = iteration('$filter', [1, 2], True, limit=1)
                if shape == 'unused': expr = {'$cond': [True, 1, expr]}
                query = {'$expr': expr}
                if mode == 'find_projection': command = {'find': 'rows', 'projection': {'_id': 1, 'r': expr}}
                elif mode == 'find_query': command = {'find': 'rows', 'filter': query}
                elif mode == 'aggregate_project': command = {'aggregate': 'rows', 'pipeline': [{'$project': {'_id': 1, 'r': expr}}], 'cursor': {}}
                elif mode == 'aggregate_match': command = {'aggregate': 'rows', 'pipeline': [{'$match': query}], 'cursor': {}}
                elif mode == 'count': command = {'count': 'rows', 'query': query}
                elif mode == 'update_query': command = {'update': 'rows', 'updates': [{'q': query, 'u': {'$set': {'r': 1}}, 'multi': True}]}
                elif mode == 'update_pipeline': command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': True}]}
                elif mode == 'delete_query': command = {'delete': 'rows', 'deletes': [{'q': query, 'limit': 0}]}
                elif mode == 'find_let': command = {'find': 'rows', 'let': {'unused': expr}}
                else: command = {'aggregate': 'rows', 'pipeline': [], 'cursor': {}, 'let': {'unused': expr}}
                command.update(apiVersion='1', apiStrict=strict)
                try:
                    reply = db.command(command)
                    if 'cursor' in reply:
                        cursor = reply['cursor']; assert not cursor['id'], cursor
                        reply = {'rows': [BSON.encode(row).hex() for row in cursor['firstBatch']]}
                    else:
                        reply = {key: reply[key] for key in ['n', 'nModified'] if key in reply} | {
                            'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                except OperationFailure as error: reply = {'error': error.code, 'name': error.details.get('codeName')}
                actual.append((reply, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
