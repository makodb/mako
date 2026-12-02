import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_quantile_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, v: [4, 1, 3, 2]},
            {_id: 1, v: [[9], 12, 'x', 6]},
            {_id: 2, v: [Decimal128.fromString('1.25'), Decimal128.fromString('2.75')]},
            {_id: 3, v: NaN}, {_id: 4, v: [NaN]}, {_id: 5},
        ]);
        const median = {$median: {input: '$v', method: 'approximate'}};
        const percentile = {$percentile: {input: '$v', p: '$$ps', method: 'approximate'}};
        const projected = await rows.aggregate([
            {$sort: {_id: 1}}, {$project: {m: median, p: percentile}},
        ], {let: {ps: [1, .5, 0, .5]}, batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, m: 2, p: [4, 2, 1, 2]},
            {_id: 1, m: 6, p: [12, 6, 6, 6]},
            {_id: 2, m: 1.25, p: [2.75, 1.25, 1.25, 1.25]},
            {_id: 3, m: NaN, p: [NaN, NaN, NaN, NaN]},
            {_id: 4, m: null, p: [null, null, null, null]},
            {_id: 5, m: null, p: [null, null, null, null]},
        ]);
        const selected = await rows.find({$expr: {$eq: [median, 2]}}).project({_id: 1}).toArray();
        assert.deepEqual(selected, [{_id: 0}]);
        const updated = await rows.updateMany({}, [{$set: {m: median}}]);
        assert.equal(updated.matchedCount, 6);
        assert.equal(updated.modifiedCount, 6);
        const result = await rows.find({}, {projection: {m: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(result, projected.map(({_id, m}) => ({_id, m})));
        await assert.rejects(rows.aggregate([{$project: {p: {$percentile: {
            input: '$v', p: {$percentile: {input: [0, .5, 1], p: [.5], method: 'approximate'}},
            method: 'approximate',
        }}}}]).toArray(), error => error.code === 7750300);
        observations.push([projected, selected, result]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node median and percentile expressions passed');
