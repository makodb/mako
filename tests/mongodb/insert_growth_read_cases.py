"""Oversized generated-id records through scans, indexes and spilled cursors."""
from bson import BSON

from insert_growth_cases import MAXIMUM, fingerprint, sequence_database, sized


def insert_growth_reads(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address, socketTimeoutMS=180000) as connection, sequence_database(address, 'insert_growth_reads') as wire:
            database = connection.insert_growth_reads
            database.rows.drop()
            for start in range(0, 8, 2):
                rows = [sized({'rank': rank}, MAXIMUM) for rank in [7 - start, 6 - start]]
                assert wire.command({'insert': 'rows', 'documents': rows})['n'] == 2
            ids = [row['_id'] for row in database.rows.find({}, {'_id': 1}).sort('_id')]
            assert len(ids) == 8
            database.command({'createIndexes': 'rows', 'indexes': [
                {'key': {'rank': 1}, 'name': 'rank_1'}]})
            commands = [
                {'find': 'rows', 'batchSize': 0},
                {'find': 'rows', 'sort': {'rank': 1}, 'hint': {'$natural': 1}, 'allowDiskUse': True, 'batchSize': 1},
                {'find': 'rows', 'sort': {'rank': -1}, 'hint': {'$natural': 1}, 'allowDiskUse': True, 'batchSize': 0},
                {'find': 'rows', 'hint': 'rank_1', 'batchSize': 1},
                {'find': 'rows', 'filter': {'$or': [
                    {'_id': {'$gte': ids[0], '$lte': ids[4]}},
                    {'_id': {'$gte': ids[3], '$lte': ids[-1]}}]},
                 'sort': {'_id': 1}, 'hint': '_id_', 'batchSize': 1},
                {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 1}},
                {'aggregate': 'rows', 'pipeline': [{'$sort': {'rank': 1}}],
                 'allowDiskUse': True, 'cursor': {'batchSize': 0}},
            ]
            for command in commands:
                cursor = database.command(command)['cursor']
                rows = cursor.get('firstBatch', [])
                sizes = [len(rows)]
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})['cursor']
                    sizes.append(len(cursor['nextBatch']))
                    rows.extend(cursor['nextBatch'])
                assert len(rows) == 8 and all(size <= 1 for size in sizes), (command, sizes)
                assert all(len(BSON.encode(row)) == MAXIMUM + 17 for row in rows)
                actual.append(([row['rank'] for row in rows], [fingerprint(row) for row in rows], sizes))
            assert list(database.rows.aggregate([{'$count': 'n'}])) == [{'n': 8}]
            projected = list(database.rows.aggregate([{'$project': {'_id': 0, 'rank': 1}}]))
            assert sorted(row['rank'] for row in projected) == list(range(8))
            if expected is not None:
                assert actual == expected, [(i, a[0], b[0], a[2], b[2]) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
            expected = actual
    return len(expected) + 2
