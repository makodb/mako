"""Zip row allocation counts include missing slots omitted from BSON output."""
from itertools import product
from bson import BSON
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from group_n_cases import traced


def expression_zip_memory(addresses, client):
    cases = list(product(['equal', 'padding', 'missing'], [-1, 0, 1], [False, True], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_zip_memory; connection.drop_database(db.name); actual = []
            for shape, offset, group, disk in cases:
                count = 1024; limit = 2**31-1
                payloads, overhead = (1, 112) if shape == 'missing' else (2, 136)
                length = (limit-count*overhead)//(count*payloads)
                extra = limit-count*(overhead+payloads*length)+offset
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'x'*length, 'pad': 'p'*(length+extra)})
                if shape == 'equal': args = {'inputs': [['$v']*count, ['$v']*(count-1)+['$pad']]}
                elif shape == 'padding': args = {'inputs': [['$v']*count, ['$v']*(count-1)], 'useLongestLength': True, 'defaults': [0, '$pad']}
                else: args = {'inputs': [['$v']*(count-1)+['$pad'], []], 'useLongestLength': True, 'defaults': [0, '$$REMOVE']}
                expr = {'$isArray': {'$zip': args}}
                pipeline = ([{'$group': {'_id': None, 'r': {'$first': expr}}}] if group else
                            [{'$project': {'_id': 0, 'r': expr}}])
                trace = traced(db, pipeline, allowDiskUse=disk)
                errors = [row for row in trace if 'error' in row]
                assert bool(errors) == (offset > 0), (shape, offset, group, disk, trace)
                if errors: assert errors[0][2] == 146, errors
                actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_zip_constant_memory(addresses, client):
    # Absorbed projections and source queries reparse folded constants as BSON.
    # Direct find projections and residual pipeline stages retain object layout.
    modes = ['aggregate', 'blocked', 'group', 'projection', 'query', 'match',
             'blocked_match', 'count', 'update', 'delete']
    cases = list(product(modes, [-1, 0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_zip_constant_memory
            connection.drop_database(db.name); actual = []
            for mode, offset in cases:
                reparsed = mode in ['aggregate', 'query', 'match', 'count', 'update', 'delete']
                count = (100*1024*1024)//(140 if reparsed else 261)+offset
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'n': count})
                expr = {'$isArray': {'$map': {'input': {'$range': [0, '$n']}, 'in': {'a': 1}}}}
                predicate = {'$expr': expr}
                # Multi-delete can yield and recheck matches using its original
                # predicate. A false predicate isolates scan allocation here.
                if mode == 'delete': predicate = {'$expr': {'$not': [expr]}}
                prefix = [{'$group': {'_id': None, 'n': {'$first': '$n'}}}]
                if mode in ['aggregate', 'blocked', 'group', 'match', 'blocked_match']:
                    pipeline = prefix if mode in ['blocked', 'blocked_match'] else []
                    if mode == 'group': pipeline += [{'$group': {'_id': None, 'r': {'$first': expr}}}]
                    elif mode in ['match', 'blocked_match']: pipeline += [{'$match': predicate}]
                    else: pipeline += [{'$project': {'_id': 0, 'r': expr}}]
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {}}
                elif mode == 'projection': command = {'find': 'rows', 'projection': {'_id': 0, 'r': expr}}
                elif mode == 'query': command = {'find': 'rows', 'filter': predicate}
                elif mode == 'count': command = {'count': 'rows', 'query': predicate}
                elif mode == 'update': command = {'update': 'rows', 'updates': [{'q': predicate, 'u': {'$set': {'ok': True}}, 'multi': True}]}
                else: command = {'delete': 'rows', 'deletes': [{'q': predicate, 'limit': 0}]}
                try:
                    reply = db.command(command)
                    if reply.get('writeErrors'): result = {'error': reply['writeErrors'][0]['code']}
                    elif 'cursor' in reply:
                        assert reply['cursor']['id'] == 0, reply
                        result = {'rows': [BSON.encode(row).hex() for row in reply['cursor']['firstBatch']]}
                    else: result = {'n': reply['n']}
                except OperationFailure as error: result = {'error': error.code}
                if expected is None:
                    assert result.get('error') == (146 if offset > 0 else None), (mode, offset, result)
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({})]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_zip_scan_memory(addresses, client):
    scans = [(mode, hint, key, offset)
             for mode, hint, key, offset in product(
                 ['query', 'match', 'count'], ['none', 'natural', 'identifier', 'secondary'],
                 [None, '_id', 'n'], [-1, 0, 1])
             if not (hint == 'none' and key == 'n')]
    writes = list(product(['update', 'delete_one', 'delete_false'], ['none'], [None, '_id'], [-1, 0, 1]))
    cases = scans+writes
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_zip_scan_memory
            connection.drop_database(db.name); actual = []
            for mode, hint, key, offset in cases:
                bounded = (hint in ['none', 'identifier'] and key == '_id'
                           or hint == 'secondary' and key == 'n')
                count = (100*1024*1024)//(268 if bounded else 140)+offset
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'n': count})
                db.rows.create_index('n')
                expr = {'$isArray': {'$map': {'input': {'$range': [0, '$n']}, 'in': {'a': 1}}}}
                predicate = {'$expr': {'$not': [expr]} if mode == 'delete_false' else expr}
                if key is not None: predicate[key] = 0 if key == '_id' else count
                if mode == 'query': command = {'find': 'rows', 'filter': predicate}
                elif mode == 'match': command = {'aggregate': 'rows', 'pipeline': [{'$match': predicate}], 'cursor': {}}
                elif mode == 'count': command = {'count': 'rows', 'query': predicate}
                elif mode == 'update': command = {'update': 'rows', 'updates': [{'q': predicate, 'u': {'$set': {'ok': True}}, 'multi': True}]}
                else: command = {'delete': 'rows', 'deletes': [{'q': predicate, 'limit': int(mode == 'delete_one')}]}
                if hint != 'none': command['hint'] = {'$natural': 1} if hint == 'natural' else '_id_' if hint == 'identifier' else 'n_1'
                try:
                    reply = db.command(command)
                    if reply.get('writeErrors'): result = {'error': reply['writeErrors'][0]['code']}
                    elif 'cursor' in reply:
                        assert reply['cursor']['id'] == 0, reply
                        result = {'rows': [BSON.encode(row).hex() for row in reply['cursor']['firstBatch']]}
                    else: result = {'n': reply['n']}
                except OperationFailure as error: result = {'error': error.code}
                if expected is None:
                    assert result.get('error') == (146 if offset > 0 else None), (mode, hint, key, offset, result)
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({})]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
