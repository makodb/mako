import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
const operators = ['$sum', '$avg', '$min', '$max', '$stdDevPop', '$stdDevSamp'];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_accumulator_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, v: [3, 1, 2]}, {_id: 1, v: [null, 'x', [9], 4]},
            {_id: 2, v: [Decimal128.fromString('1.25'), Decimal128.fromString('2.75')]},
            {_id: 3, v: []}, {_id: 4},
        ]);
        const result = Object.fromEntries(operators.map(op => [op.slice(1), {[op]: '$v'}]));
        const projected = await rows.aggregate([
            {$sort: {_id: 1}}, {$project: {r: result}},
        ], {batchSize: 1}).toArray();
        assert.deepEqual(projected[0], {_id: 0, r: {
            sum: 6, avg: 2, min: 1, max: 3, stdDevPop: Math.sqrt(2/3), stdDevSamp: 1,
        }});
        assert.deepEqual(projected[1], {_id: 1, r: {
            sum: 4, avg: 4, min: 4, max: [9], stdDevPop: 0, stdDevSamp: null,
        }});
        assert.equal(projected[2].r.sum.toString(), '4.00');
        assert.equal(projected[2].r.avg.toString(), '2.00');
        for (const index of [3, 4]) assert.deepEqual(projected[index].r, {
            sum: 0, avg: null, min: null, max: null, stdDevPop: null, stdDevSamp: null,
        });
        const selected = await rows.find({$expr: {$eq: [{$sum: '$v'}, 6]}}, {
            projection: {_id: 1, r: {$avg: '$v'}},
        }).toArray();
        assert.deepEqual(selected, [{_id: 0, r: 2}]);
        const updated = await rows.updateMany({}, [{$set: {r: result}}]);
        assert.equal(updated.modifiedCount, 5);
        const stored = await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {xs: [2, 4], r: {$avg: '$$xs'}},
        }).toArray();
        assert.deepEqual(bound, [{r: 3}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$sum: {$unknown: 1}}}}]).toArray(),
            error => error.code === 168);
        observations.push([projected, selected, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node sum, average, extrema and deviation expressions passed');
