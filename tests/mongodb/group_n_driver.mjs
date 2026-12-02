import assert from 'node:assert/strict';
import {MongoClient, Decimal128, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('group_n_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 10}, (_, i) => ({_id: i, n: i % 2 + 2, v: i})));
        const result = await rows.aggregate([
            {$sort: {_id: 1}},
            {$group: {_id: {n: '$n'}, first: {$firstN: {n: '$n', input: '$v'}},
                last: {$lastN: {n: '$n', input: '$v'}}}},
            {$sort: {'_id.n': 1}},
        ], {batchSize: 1, allowDiskUse: true}).toArray();
        assert.deepEqual(result, [
            {_id: {n: 2}, first: [0, 2], last: [6, 8]},
            {_id: {n: 3}, first: [1, 3, 5], last: [5, 7, 9]},
        ]);
        const large = await rows.aggregate([
            {$sort: {_id: 1}},
            {$group: {_id: null, first: {$firstN: {n: Decimal128.fromString('2'), input: '$v'}},
                last: {$lastN: {n: Long.fromString('9223372036854775807'), input: '$v'}}}},
        ]).toArray();
        assert.deepEqual(large, [{_id: null, first: [0, 1], last: Array.from({length: 10}, (_, i) => i)}]);
        await assert.rejects(rows.aggregate([{$group: {_id: null, n: {$firstN: {n: 0, input: '$v'}}}}]).toArray(),
            error => error.code === 7548606);
        observations.push([result, large]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node firstN and lastN accumulators passed');
