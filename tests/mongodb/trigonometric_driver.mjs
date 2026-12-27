import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
const unary = ['acos', 'acosh', 'asin', 'asinh', 'atan', 'atanh', 'cos', 'cosh',
    'sin', 'sinh', 'tan', 'tanh', 'degreesToRadians', 'radiansToDegrees'];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('trigonometric_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 1}, {_id: 1, v: Decimal128.fromString('1.00')}, {_id: 2, v: null}]);
        const fields = Object.fromEntries(unary.map(name => [name, {['$' + name]: '$v'}]));
        fields.atan2 = {$atan2: ['$v', '$v']};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.equal(projected[0].acos, 0);
        assert.equal(projected[0].acosh, 0);
        assert.equal(projected[0].atanh, Infinity);
        for (const name of [...unary, 'atan2']) {
            assert.equal(projected[1][name]._bsontype, 'Decimal128');
            assert.equal(projected[2][name], null);
        }
        const selected = await rows.find({$expr: {$ne: [{$sin: '$v'}, null]}}, {projection: fields}).sort({_id: 1}).toArray();
        assert.deepEqual(selected, projected.slice(0, 2));
        const updated = await rows.updateMany({}, [{$set: fields}]);
        assert.equal(updated.modifiedCount, 3);
        assert.deepEqual(await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray(), projected);
        const first = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$sin: '$$x'}}}], {let: {x: 0}, batchSize: 1});
        const second = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$sin: '$$x'}}}], {let: {x: 1}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [0, projected[0].sin, 0, projected[0].sin]);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            mapped: {$map: {input: [-1, 0, 1], as: 'value', in: {$atan: '$$value'}}},
            local: {$let: {vars: {value: 0}, in: {$sinh: '$$value'}}},
            angle: {$radiansToDegrees: {$atan2: [1, 1]}},
        }}]).toArray();
        assert.equal(bound[0].mapped[1], 0);
        assert.equal(bound[0].mapped[0], -bound[0].mapped[2]);
        assert.equal(bound[0].local, 0);
        assert.equal(bound[0].angle, 45);
        await rows.insertOne({_id: 3, v: 2});
        await assert.rejects(rows.updateOne({_id: 3}, [{$set: {before: true}}, {$set: {r: {$acos: '$v'}}}]), error => error.code === 50989);
        assert.deepEqual(await rows.findOne({_id: 3}), {_id: 3, v: 2});
        await assert.rejects(rows.aggregate([{$match: {_id: 3}}, {$group: {_id: {$acos: '$v'}}}]).toArray(), error => error.code === 50989);
        await assert.rejects(rows.aggregate([{$group: {_id: {$acos: '$v'}}}]).toArray(), error => error.code === 7157803);
        observations.push({projected, selected, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node trigonometric expressions, decimal types, writes and cursor variables passed');
