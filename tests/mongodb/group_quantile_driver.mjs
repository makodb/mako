import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('group_quantile_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            ...Array.from({length: 10}, (_, i) => ({_id: i, k: i % 2, v: i})),
            {_id: 10, k: 2, v: [1, 2]}, {_id: 11, k: 2},
        ]);
        const result = await rows.aggregate([
            {$group: {_id: '$k',
                median: {$median: {input: '$v', method: 'approximate'}},
                quantiles: {$percentile: {input: '$v', p: '$$ps', method: 'approximate'}}}},
            {$sort: {_id: 1}},
        ], {let: {ps: [1, .5, 0, .5]}, batchSize: 1, allowDiskUse: true}).toArray();
        assert.deepEqual(result, [
            {_id: 0, median: 4, quantiles: [8, 4, 0, 4]},
            {_id: 1, median: 5, quantiles: [9, 5, 1, 5]},
            {_id: 2, median: null, quantiles: [null, null, null, null]},
        ]);
        const decimals = db.collection('decimals');
        await decimals.insertMany([{v: Decimal128.fromString('1.25')}, {v: Decimal128.fromString('2.75')}]);
        const converted = await decimals.aggregate([{$group: {_id: null,
            median: {$median: {input: '$v', method: 'approximate'}},
            quantiles: {$percentile: {input: '$v', p: [0, Decimal128.fromString('.5'), 1], method: 'approximate'}},
        }}]).toArray();
        assert.deepEqual(converted, [{_id: null, median: 1.25, quantiles: [1.25, 1.25, 2.75]}]);
        for (const [spec, code] of [
            [{$percentile: {input: '$v', p: [], method: 'approximate'}}, 7750301],
            [{$percentile: {input: '$v', p: [1.1], method: 'approximate'}}, 7750303],
            [{$median: {input: '$v', method: 'discrete'}}, 2],
            [{$median: {input: '$v', p: [.5], method: 'approximate'}}, 40415],
        ]) {
            await assert.rejects(rows.aggregate([{$group: {_id: null, q: spec}}]).toArray(), error => error.code === code);
        }
        observations.push([result, converted]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node median and percentile accumulators passed');
