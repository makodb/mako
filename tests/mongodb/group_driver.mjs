import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('group_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 240}, (_, i) => ({_id: i, k: i % 3, v: i, a: [1, 10]})));
        await rows.createIndex({a: 1}, {name: 'candidate'});
        const counts = [await rows.countDocuments(), await rows.countDocuments({k: 1}),
            await rows.countDocuments({a: {$lt: 2, $gt: 8}}, {hint: 'candidate', skip: 3, limit: 7}),
            await db.collection('missing').countDocuments({})];
        assert.deepEqual(counts, [240, 80, 7, 0]);
        const grouped = await rows.aggregate([
            {$sort: {_id: 1}},
            {$group: {_id: '$k', n: {$count: {}}, sum: {$sum: '$v'}, avg: {$avg: '$v'},
                first: {$first: '$v'}, last: {$last: '$v'}}},
            {$sort: {_id: 1}},
        ], {batchSize: 1, allowDiskUse: true}).toArray();
        assert.deepEqual(grouped, [0, 1, 2].map(k => ({_id: k, n: 80, sum: 9480 + 80 * k,
            avg: 118.5 + k, first: k, last: 237 + k})));
        observations.push({counts, grouped});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node group accumulators and countDocuments passed');
