import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        await client.connect();
        const db = client.db('read_collation_node');
        try {
            await db.dropDatabase();
            const rows = db.collection('rows');
            await rows.insertMany(['a2', 'é', 'A', 'a10', 'a', 'e\u0301'].map((k, _id) => ({_id, k})));
            await rows.createIndex({k: 1}, {name: 'candidate'});
            const collation = {locale: 'simple', strength: 1, numericOrdering: true, normalization: true};
            const expected = ['A', 'a', 'a10', 'a2', 'e\u0301', 'é'];
            const find = rows.find({}).collation(collation).hint('candidate').sort({k: 1}).batchSize(1);
            assert.deepEqual((await find.toArray()).map(row => row.k), expected);
            const aggregate = rows.aggregate([{$sort: {k: 1}}], {collation, hint: 'candidate', batchSize: 1});
            assert.deepEqual((await aggregate.toArray()).map(row => row.k), expected);
            assert.equal(await rows.countDocuments({k: 'a'}, {collation}), 1);
            assert.equal(await rows.countDocuments({k: 'é'}, {collation}), 1);
            assert.deepEqual(await rows.find({k: 'a'}).collation({}).toArray(), [{_id: 4, k: 'a'}]);
            assert.deepEqual(await db.collection('missing').aggregate([], {collation}).toArray(), []);
            await assert.rejects(rows.find({}).collation({locale: 1}).toArray(), {code: 14});
            await assert.rejects(rows.aggregate([], {collation: {locale: 'simple', strength: 6}}).toArray(), {code: 2});
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node explicit binary collation, cursor continuation and Stable API passed');
