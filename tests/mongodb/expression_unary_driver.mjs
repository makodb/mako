import assert from 'node:assert/strict';
import {MongoClient, Decimal128, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_unary_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: -1.25}, {_id: 1, v: Decimal128.fromString('-2.50')}]);
        const expressions = {magnitude: {$abs: '$v'}, upper: {$ceil: '$v'}, lower: {$floor: '$v'}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: expressions}], {batchSize: 1}).toArray();
        assert.deepEqual(projected[0], {_id: 0, magnitude: 1.25, upper: -1, lower: -2});
        assert.equal(projected[1].magnitude.toString(), '2.50');
        assert.equal(projected[1].upper.toString(), '-2');
        assert.equal(projected[1].lower.toString(), '-3');
        const selected = await rows.find({$expr: {$eq: [expressions.upper, -1]}}, {projection: expressions}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        const grouped = await rows.aggregate([{$group: {_id: null, total: {$sum: expressions.magnitude}}}]).toArray();
        assert.equal(grouped[0].total.toString(), '3.75');
        const updated = await rows.updateMany({}, [{$set: expressions}]);
        assert.equal(updated.modifiedCount, 2);
        const stored = await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {x: -2.5, r: {$abs: {$floor: '$$x'}}},
        }).toArray();
        assert.deepEqual(bound, [{r: 3}]);
        const specials = await rows.aggregate([{$limit: 1}, {$project: {
            _id: 0, sign: {$abs: -0}, rounded: {$ceil: -.5},
            huge: {$floor: Decimal128.fromString('1E34')},
        }}]).toArray();
        assert(Object.is(specials[0].sign, 0));
        assert(Object.is(specials[0].rounded, -0));
        assert.equal(specials[0].huge.toString(), 'NaN');
        await assert.rejects(rows.aggregate([{$project: {r: {$abs: Long.MIN_VALUE}}}]).toArray(),
            error => error.code === 28680);
        await rows.insertOne({_id: 2, v: Long.MIN_VALUE});
        await assert.rejects(rows.aggregate([{$group: {_id: {$abs: '$v'}}}]).toArray(),
            error => error.code === 7157701);
        observations.push([projected, selected, grouped, stored, bound, specials]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node absolute value, ceiling and floor expressions passed');
