import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('logarithm_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 1}, {_id: 1, v: 100},
            {_id: 2, v: Decimal128.fromString('100')},
            {_id: 3, v: Decimal128.fromString('1.00')}, {_id: 4, v: null}]);
        const fields = {natural: {$ln: '$v'}, common: {$log10: '$v'}, binary: {$log: ['$v', 2]}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.equal(projected[0].natural, 0);
        assert.equal(projected[1].common, 2);
        assert.equal(projected[2].common.toString(), '2');
        assert.equal(projected[3].natural._bsontype, 'Decimal128');
        assert.equal(projected[4].natural, null);
        const selected = await rows.find({$expr: {$eq: [{$log10: '$v'}, 2]}}, {projection: fields}).sort({_id: 1}).toArray();
        assert.deepEqual(selected, projected.slice(1, 3));
        const updated = await rows.updateMany({}, [{$set: fields}]);
        assert.equal(updated.modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray(), projected);
        const first = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$log10: '$$x'}}}], {let: {x: 10}, batchSize: 1});
        const second = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$log10: '$$x'}}}], {let: {x: 100}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [1, 2, 1, 2]);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            mapped: {$map: {input: [1, 10, 100], as: 'value', in: {$log10: '$$value'}}},
            local: {$let: {vars: {base: 0.5}, in: {$log: [2, '$$base']}}},
        }}]).toArray();
        assert.deepEqual(bound, [{mapped: [0, 1, 2], local: -1}]);
        await rows.insertOne({_id: 5, v: 0});
        await assert.rejects(rows.updateOne({_id: 5}, [{$set: {before: true}}, {$set: {r: {$ln: '$v'}}}]), error => error.code === 28766);
        assert.deepEqual(await rows.findOne({_id: 5}), {_id: 5, v: 0});
        await assert.rejects(rows.aggregate([{$group: {_id: {$ln: '$v'}}}]).toArray(), error => error.code === 7157706);
        await assert.rejects(rows.aggregate([{$group: {_id: {$log: ['$v', 2]}}}]).toArray(), error => error.code === 28758);
        observations.push({projected, selected, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node logarithms, decimal types, writes and cursor variables passed');
