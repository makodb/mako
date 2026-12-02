import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_binary_node');
    try {
        const rows = db.collection('rows');
        const date = new Date('2020-01-01T00:00:00.000Z');
        await rows.insertMany([
            {_id: 0, gross: 12, discount: 2, quantity: 4, date},
            {_id: 1, gross: Decimal128.fromString('8.00'), discount: 1, quantity: 2, date},
        ]);
        const net = {$subtract: ['$gross', '$discount']};
        const each = {$divide: [net, '$quantity']};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            each, earlier: {$subtract: ['$date', 1.5]},
            milliseconds: {$subtract: ['$date', new Date(date.getTime()-100)]},
        }}], {batchSize: 1}).toArray();
        assert.equal(projected[0].each, 2.5);
        assert.equal(projected[1].each.toString(), '3.50');
        for (const row of projected) {
            assert.equal(row.earlier.getTime(), date.getTime()-2);
            assert.equal(row.milliseconds, 100);
        }
        const selected = await rows.find({$expr: {$eq: [each, 2.5]}}, {projection: {_id: 1, each}}).toArray();
        assert.deepEqual(selected, [{_id: 0, each: 2.5}]);
        const grouped = await rows.aggregate([{$group: {_id: null, total: {$sum: each}}}]).toArray();
        assert.equal(grouped[0].total.toString(), '6.00');
        const updated = await rows.updateMany({}, [{$set: {each}}]);
        assert.equal(updated.modifiedCount, 2);
        const stored = await rows.find({}, {projection: {_id: 1, each: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected.map(({_id, each}) => ({_id, each})));
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {x: 12, r: {$divide: [{$subtract: ['$$x', 2]}, 4]}},
        }).toArray();
        assert.deepEqual(bound, [{r: 2.5}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$divide: ['$gross', 0]}}}]).toArray(),
            error => error.code === 2);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$divide: ['$gross', 0]}}}}]).toArray(),
            error => error.code === 4848401);
        await assert.rejects(rows.aggregate([{$project: {r: {$subtract: [1, '$date']}}}]).toArray(),
            error => error.code === 14);
        observations.push([projected, selected, grouped, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node subtraction and division expressions passed');
