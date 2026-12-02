import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_math_node');
    try {
        const rows = db.collection('rows');
        const date = new Date('2020-01-01T00:00:00.000Z');
        await rows.insertMany([
            {_id: 0, price: 3, quantity: 4, fee: 2, date},
            {_id: 1, price: Decimal128.fromString('1.25'), quantity: 2, fee: 1, date},
        ]);
        const product = {$multiply: ['$price', '$quantity']};
        const total = {$add: [product, '$fee']};
        const projected = await rows.aggregate([
            {$sort: {_id: 1}}, {$project: {
                total, after: {$add: ['$date', 1.5, 1.5]}, before: {$add: [1.5, 1.5, '$date']},
            }},
        ], {batchSize: 1}).toArray();
        assert.equal(projected[0].total, 14);
        assert.equal(projected[1].total.toString(), '3.50');
        for (const row of projected) {
            assert.equal(row.after.getTime(), date.getTime()+4);
            assert.equal(row.before.getTime(), date.getTime()+3);
        }
        const selected = await rows.find({$expr: {$eq: [total, 14]}}, {
            projection: {_id: 1, total},
        }).toArray();
        assert.deepEqual(selected, [{_id: 0, total: 14}]);
        const grouped = await rows.aggregate([{$group: {_id: null, total: {$sum: product}}}]).toArray();
        assert.equal(grouped[0].total.toString(), '14.50');
        const updated = await rows.updateMany({}, [{$set: {total}}]);
        assert.equal(updated.modifiedCount, 2);
        const stored = await rows.find({}, {projection: {_id: 1, total: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected.map(({_id, total}) => ({_id, total})));
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r', add: {$add: []}, multiply: {$multiply: []}}}], {
            let: {x: 3, r: {$multiply: [{$add: ['$$x', 1]}, 2]}},
        }).toArray();
        assert.deepEqual(bound, [{r: 8, add: 0, multiply: 1}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$multiply: '$date'}}}]).toArray(),
            error => error.code === 14);
        const nulls = await rows.aggregate([{$project: {r: {$add: [null, {$size: '$price'}]}}}]).toArray();
        assert(nulls.every(row => row.r === null));
        observations.push([projected, selected, grouped, stored, bound, nulls]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node add and multiply expressions passed');
