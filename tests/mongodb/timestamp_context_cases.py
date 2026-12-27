"""Update command clock snapshots across preparation, execution and failures."""
from bson import Timestamp

from update_cases import outcome


def timestamp_context_cases(addresses, client):
    zero = Timestamp(0, 0)
    count = 0
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.timestamp_context
            database.clock.drop()
            database.clock.insert_one({'_id': 1})
            for mode in ['matched', 'unmatched', 'parse-error', 'immutable', 'modifier', 'insert']:
                for ordered in [False, True]:
                    for bypass in [False, True]:
                        database.rows.drop()
                        database.rows.insert_many([{'_id': 1}, {'_id': 2}])
                        database.clock.update_one({}, {'$currentDate': {'t': {'$type': 'timestamp'}}})
                        before = database.clock.find_one({})['t']
                        query = {'_id': 1, '$expr': {'$eq': ['$$CLUSTER_TIME', before]}}
                        first = {'q': query, 'u': {'a': zero, 'b': zero}}
                        if mode == 'unmatched':
                            query['_id'] = 99
                        elif mode == 'parse-error':
                            query['$unknown'] = 1
                        elif mode == 'immutable':
                            first['u']['_id'] = 99
                        elif mode == 'modifier':
                            first['u'] = {'$currentDate': {'a': {'$type': 'timestamp'}}}
                        elif mode == 'insert':
                            query['_id'] = 99
                            first['upsert'] = True
                            # Expression predicates cannot be used in an upsert.
                            del query['$expr']
                        reply = outcome(database, {'update': 'rows', 'ordered': ordered,
                            'bypassEmptyTsReplacement': bypass, 'updates': [first,
                                {'q': {'_id': 2}, 'u': [{'$set': {'seen': '$$CLUSTER_TIME'}}]}]})
                        failed = mode in ['parse-error', 'immutable']
                        if failed:
                            assert reply['writeErrors'] == [{'index': 0, 'code': 2 if mode == 'parse-error' else 66}], reply
                        else:
                            assert 'writeErrors' not in reply, reply
                        row = database.rows.find_one({'_id': 2})
                        assert row == ({'_id': 2} if failed and ordered else {'_id': 2, 'seen': before}), (mode, ordered, bypass, row, before)
                        current = database.command({'find': 'clock', 'projection': {
                            't': '$$CLUSTER_TIME'}, 'limit': 1})['cursor']['firstBatch'][0]['t']
                        if mode == 'modifier' or not bypass:
                            assert current > before
                        else:
                            assert current == before
                        count += 1
    return count // len(addresses)
