"""Raw BSON tags stay distinct from missing zip slots, including set hashing."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_let_raw_cases import legacy
from expression_zip_cases import ROW


def expression_zip_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], ['input', 'member', 'default', 'inputs', 'defaults', 'longest'], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_zip_raw; connection.drop_database(db.name); actual = []
            for kind, position, mode in cases:
                scalar = None if kind == 'undefined' else 'x'
                literal = legacy({'$literal': scalar}, '$literal', kind)
                db.rows.delete_many({})
                source = legacy(ROW | {'v': [scalar, 1]}, '0', kind) if position == 'member' else ROW
                db.command({'insert': 'rows', 'documents': [source]})
                args = {'inputs': ['$v', '$w'], 'defaults': [0, '$$REMOVE'], 'useLongestLength': True}
                if position == 'input': args['inputs'] = [literal, '$w']
                elif position == 'default': args['defaults'] = [0, literal]
                elif position in ['inputs', 'defaults', 'longest']:
                    field = 'useLongestLength' if position == 'longest' else position
                    args[field] = scalar; args = legacy(args, field, kind)
                actual.append(observe(db, {'$zip': args}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_zip_missing_sets(addresses, client):
    missing = {'$arrayElemAt': [{'$zip': {'inputs': [[0], []], 'useLongestLength': True, 'defaults': [0, '$$REMOVE']}}, 0]}
    cases = list(product(['undefined', 'symbol'], ['$setUnion', '$setIntersection', '$setDifference', '$setEquals', '$setIsSubset', '$in', '$indexOfArray'], [False, True], MODES[:3]))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_zip_missing_sets; connection.drop_database(db.name); db.rows.insert_one(ROW)
            actual = []
            for kind, op, reverse, mode in cases:
                scalar = None if kind == 'undefined' else 'x'
                other = legacy({'$literal': [scalar]}, '0', kind)
                left, right = (other, missing) if reverse else (missing, other)
                if op == '$in': expr = {op: [{'$arrayElemAt': [left, 0 if reverse else 1]}, right]}
                elif op == '$indexOfArray': expr = {op: [right, {'$arrayElemAt': [left, 0 if reverse else 1]}]}
                else: expr = {op: [left, right]}
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_zip_group_missing(addresses, client):
    missing = {'$slice': [{'$arrayElemAt': [{'$zip': {'inputs': [[], [1]], 'useLongestLength': True, 'defaults': ['$$REMOVE', 0]}}, 0]}, 1]}
    undefined = legacy({'$literal': [None]}, '0', 'undefined')
    key = {'$switch': {'branches': [
        {'case': {'$eq': ['$kind', 0]}, 'then': []},
        {'case': {'$eq': ['$kind', 1]}, 'then': missing},
        {'case': {'$eq': ['$kind', 2]}, 'then': undefined},
    ], 'default': [None]}}
    cases = list(product([1, -1], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_zip_group_missing; connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'kind': i % 4} for i in range(8)]); actual = []
            for direction, batch in cases:
                pipeline = [{'$sort': {'_id': direction}}, {'$project': {'k': key}}, {'$group': {
                    '_id': '$k', 'n': {'$sum': 1}, 'first': {'$first': '$k'}, 'last': {'$last': '$k'},
                    'push': {'$push': '$k'}, 'set': {'$addToSet': '$k'},
                }}, {'$set': {'types': {'$map': {'input': '$_id', 'in': {'$type': '$$this'}}}}}, {'$sort': {'n': 1, 'types': 1}}]
                from group_n_cases import traced
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
