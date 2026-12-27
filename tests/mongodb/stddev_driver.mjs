import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('stddev_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, k: 0, v: 1}, {_id: 1, k: 0, v: Decimal128.fromString('2')},
            {_id: 2, k: 0, v: 3}, {_id: 3, k: 1, v: 7},
            {_id: 4, k: 2, v: [1, 2]}, {_id: 5, k: 2},
        ]);
        const grouped = await rows.aggregate([
            {$sort: {_id: 1}},
            {$group: {_id: '$k', pop: {$stdDevPop: '$v'}, sample: {$stdDevSamp: '$v'}}},
            {$sort: {_id: 1}},
        ], {batchSize: 1, allowDiskUse: true}).toArray();
        assert.deepEqual(grouped, [
            {_id: 0, pop: Math.sqrt(2 / 3), sample: 1},
            {_id: 1, pop: 0, sample: null}, {_id: 2, pop: null, sample: null},
        ]);
        observations.push(grouped);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node standard deviation accumulators passed');
