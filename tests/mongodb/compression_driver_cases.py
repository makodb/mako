"""Official PyMongo compressed writes, reads, cursor batches and no-reply writes."""
from pymongo import MongoClient, WriteConcern
from pymongo.errors import DuplicateKeyError
from compression_proxy import Proxy


def observe(rows, reference):
    """Includes the actual compressed driver frames in both directions."""


def compression_pymongo(addresses, client):
    expected = None
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for level in [-1, 0, 1, 9]:
                with Proxy(address) as proxy:
                    row = {'level': level, 'frames': proxy.frames}; captures.append(row)
                    with MongoClient('mongodb://'+proxy.address, directConnection=True, compressors=['zlib'],
                                     zlibCompressionLevel=level, serverSelectionTimeoutMS=10000,
                                     socketTimeoutMS=10000) as connection:
                        db = connection.compression_pymongo
                        connection.drop_database(db.name)
                        documents = [{'_id': i, 'payload': str(i) * 10000} for i in range(40)]
                        db.rows.insert_many(documents)
                        with connection.start_session(causal_consistency=False) as session:
                            found = list(db.rows.find({}, session=session).hint('_id_').batch_size(3))
                            assert found == documents
                            aggregate = list(db.rows.aggregate([], session=session, hint='_id_', batchSize=2))
                            assert aggregate == documents
                        assert db.rows.count_documents({}) == 40
                        assert db.rows.distinct('_id') == list(range(40))
                        try:
                            db.rows.insert_one(documents[0])
                            raise AssertionError('duplicate key accepted')
                        except DuplicateKeyError as error:
                            assert error.code == 11000
                        result = db.rows.update_many({}, {'$set': {'n': 1}})
                        assert result.modified_count == 40
                        unacknowledged = db.rows.with_options(write_concern=WriteConcern(w=0))
                        assert not unacknowledged.insert_one({'_id': 100, 'payload': 'sentinel'}).acknowledged
                        assert db.rows.find_one({'_id': 100})['payload'] == 'sentinel'
                        assert db.rows.delete_many({'n': 1}).deleted_count == 40
                        actual.append(list(db.rows.find({}, {'_id': 1})))
                        connection.drop_database(db.name)
                requests = [f for f in proxy.frames if f['direction'] == 'request' and f['compressor'] == 2]
                responses = [f for f in proxy.frames if f['direction'] == 'response' and f['compressor'] == 2]
                assert {'insert', 'find', 'aggregate', 'getMore', 'update', 'delete'} <= {f['command'] for f in requests}
                assert len(responses) >= 20, len(responses)
                assert any(f['flags'] & 2 for f in requests), 'missing compressed moreToCome write'
        finally:
            observe(captures, expected is None)
        if expected is not None:
            assert actual == expected, (actual, expected)
        expected = actual
    return len(actual)
