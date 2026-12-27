import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}/?directConnection=true`, {
        compressors: ['zlib'], zlibCompressionLevel: 6,
    });
    const db = client.db('node_compression');
    try {
        await db.dropDatabase();
        const documents = Array.from({length: 40}, (_, _id) => ({_id, payload: String(_id).repeat(10000)}));
        await db.collection('rows').insertMany(documents);
        const session = client.startSession({causalConsistency: false});
        try {
            assert.deepEqual(await db.collection('rows').find({}, {hint: '_id_', batchSize: 3, session}).toArray(), documents);
            assert.deepEqual(await db.collection('rows').aggregate([], {hint: '_id_', batchSize: 2, session}).toArray(), documents);
        } finally {
            await session.endSession();
        }
        assert.equal(await db.collection('rows').countDocuments({}), 40);
        await assert.rejects(db.collection('rows').insertOne(documents[0]), {code: 11000});
        assert.equal((await db.collection('rows').updateMany({}, {$set: {n: 1}})).modifiedCount, 40);
        assert.equal((await db.collection('rows').deleteMany({n: 1})).deletedCount, 40);
        results.push(await db.collection('rows').countDocuments({}));
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results, [0, 0]);
console.log('Node zlib writes, query results, errors and session cursor batches passed');
