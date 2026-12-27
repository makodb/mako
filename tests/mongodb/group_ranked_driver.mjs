import assert from 'node:assert/strict';
import {MongoClient, Decimal128, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('group_ranked_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 10}, (_, i) => ({_id: i, n: i % 2 + 2, k: i % 3, v: i * 10})));
        const sortBy = {k: 1, _id: -1};
        const result = await rows.aggregate([
            {$group: {_id: {n: '$n'},
                top: {$top: {sortBy, output: '$v'}},
                bottom: {$bottom: {sortBy, output: '$v'}},
                tops: {$topN: {n: '$n', sortBy, output: '$v'}},
                bottoms: {$bottomN: {n: '$n', sortBy, output: '$v'}}}},
            {$sort: {'_id.n': 1}},
        ], {batchSize: 1, allowDiskUse: true}).toArray();
        assert.deepEqual(result, [
            {_id: {n: 2}, top: 60, bottom: 20, tops: [60, 0], bottoms: [80, 20]},
            {_id: {n: 3}, top: 90, bottom: 50, tops: [90, 30, 70], bottoms: [70, 10, 50]},
        ]);
        const limits = await rows.aggregate([{$group: {_id: null,
            tops: {$topN: {n: Decimal128.fromString('2'), sortBy: {v: -1}, output: '$v'}},
            bottoms: {$bottomN: {n: Long.fromString('9223372036854775807'), sortBy: {v: -1}, output: '$v'}},
        }}]).toArray();
        assert.deepEqual(limits, [{_id: null, tops: [90, 80], bottoms: Array.from({length: 10}, (_, i) => (9-i)*10)}]);
        await assert.rejects(rows.aggregate([{$group: {_id: null, n: {$topN: {n: 0, sortBy, output: '$v'}}}}]).toArray(),
            error => error.code === 7548606);
        await assert.rejects(rows.aggregate([{$group: {_id: null, n: {$bottom: {n: 1, sortBy, output: '$v'}}}}]).toArray(),
            error => error.code === 5788002);
        observations.push([result, limits]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node top, bottom, topN and bottomN accumulators passed');
