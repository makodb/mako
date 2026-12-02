"""Set expressions in writes, command variables and multi-row group keys."""
from itertools import product

from bson import BSON
from aggregate_cases import compare
from expression_quantile_cases import read_expression
from expression_set_cases import OPERATORS, unordered_result
from group_n_cases import traced


def expression_set_updates(addresses, client):
    args = [['$v', [2, 3]], ['$missing', '$v'], [None, '$v'], ['$v', None],
            ['$v', []], [[], '$v'], ['$v', {'$divide': ['$n', 0]}],
            [[1], [1, 2]], [[], []]]
    cases = list(product(OPERATORS, args, [False, True]))
    rows = [{'_id': 0, 'v': [1, 2], 'n': 1}, {'_id': 1, 'v': 3, 'n': 1},
            {'_id': 2, 'v': None, 'n': 1}, {'_id': 3, 'n': 1}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_updates
            connection.drop_database(db.name)
            actual = []
            for op, operands, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                pipeline = [{'$set': {'r': {op: operands}}}]
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': pipeline, 'multi': multi}]}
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


def expression_set_variables(addresses, client):
    cases = [(op, value, mode) for op, value, mode in product(OPERATORS, [[], [1, 2], None, 2],
                                                             ['aggregate', 'projection', 'query'])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0})
            actual = []
            for op, value, mode in cases:
                trace = read_expression(db, '$$r', mode, **{'let': {'x': value, 'r': {op: ['$$x', [2, 3]]}}})
                actual.append(unordered_result(trace, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_group_keys(addresses, client):
    cases = list(product(['$setUnion', '$setIntersection', '$setDifference'], [False, True],
                         ['plain', 'named', 'nested']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_group_keys
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(
                [[3, 1, 3], [1, 3], [1., 3.], [2, 4], [4, 2], []])])
            actual = []
            for op, classic, shape in cases:
                key = {op: ['$v', '$v'] if op == '$setIntersection' else ['$v', []]}
                if shape == 'named': key = {'a': key}
                if shape == 'nested': key = [key]
                pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [
                    {'$group': {'_id': key, 'n': {'$sum': 1}}}]
                trace = traced(db, pipeline)
                # Project only the known set-producing position into a common
                # field before normalizing its unspecified element order.
                normalized = []
                for phase, live, rows in trace:
                    result = []
                    for encoded in rows:
                        row = BSON(bytes.fromhex(encoded)).decode()
                        value = row['_id']['a'] if shape == 'named' else row['_id'][0] if shape == 'nested' else row['_id']
                        result.append(BSON.encode({'_id': value, 'n': row['n']}).hex())
                    normalized.append((phase, live, result))
                actual.append(unordered_result(normalized, 'group_key'))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
