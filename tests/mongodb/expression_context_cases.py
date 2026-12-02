"""Search metadata is missing in queries and validated separately in pipelines."""
from itertools import product

from bson import BSON
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from expression_quantile_cases import read_expression


def search_meta_expressions():
    return ['$$SEARCH_META', '$$SEARCH_META.x', {'$type': '$$SEARCH_META'},
            {'$size': '$$SEARCH_META'}, {'$cond': [True, 1, '$$SEARCH_META']},
            {'$ifNull': ['$$SEARCH_META', 7]},
            {'$firstN': {'n': 1, 'input': '$$SEARCH_META'}},
            {'$median': {'input': '$$SEARCH_META', 'method': 'approximate'}}]


def expression_search_meta_reads(addresses, client):
    cases = list(product(search_meta_expressions(), ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_search_meta_reads
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch)
                      for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_search_meta_commands(addresses, client):
    cases = list(product(search_meta_expressions(), ['count', 'delete', 'update', 'pipeline', 'planCacheClear'],
                         ['rows', 'empty', 'missing']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_search_meta_commands
            connection.drop_database(db.name)
            db.create_collection('empty')
            actual = []
            for expr, mode, collection in cases:
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0})
                query = {'$expr': expr}
                if mode == 'count': command = {'count': collection, 'query': query}
                elif mode == 'delete': command = {'delete': collection, 'deletes': [{'q': query, 'limit': 1}]}
                elif mode == 'planCacheClear': command = {'planCacheClear': collection, 'query': query}
                else:
                    command = {'update': collection, 'updates': [{'q': query if mode == 'update' else {},
                        'u': {'$set': {'a': 1}} if mode == 'update' else [{'$set': {'a': expr}}]}]}
                try:
                    reply = db.command(command)
                    result = {key: reply[key] for key in ['n', 'nModified'] if key in reply}
                    result['errors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                except OperationFailure as error:
                    result = ('error', error.code, error.details.get('codeName'))
                actual.append((result, [BSON.encode(row).hex() for row in db[collection].find({}).sort('_id')]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
