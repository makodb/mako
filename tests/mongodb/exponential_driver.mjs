import assert from 'node:assert/strict';
import {MongoClient, Decimal128, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('exponential_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 0}, {_id: 1, v: 2},
            {_id: 2, v: Decimal128.fromString('2')},
            {_id: 3, v: Decimal128.fromString('1.00')}, {_id: 4, v: null}]);
        const fields = {natural: {$exp: '$v'}, square: {$pow: ['$v', 2]}, binary: {$pow: [2, '$v']}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.equal(projected[0].natural, 1);
        assert.equal(projected[1].square, 4);
        assert.equal(Number(projected[2].square.toString()), 4);
        assert.equal(projected[3].natural._bsontype, 'Decimal128');
        assert.equal(projected[4].natural, null);
        const selected = await rows.find({$expr: {$eq: [{$pow: ['$v', 2]}, 4]}}, {projection: fields}).sort({_id: 1}).toArray();
        assert.deepEqual(selected, projected.slice(1, 3));
        const updated = await rows.updateMany({}, [{$set: fields}]);
        assert.equal(updated.modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray(), projected);
        const first = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$pow: [2, '$$x']}}}], {let: {x: 1}, batchSize: 1});
        const second = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$pow: [2, '$$x']}}}], {let: {x: 3}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [2, 8, 2, 8]);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            mapped: {$map: {input: [0, 1, 2], as: 'value', in: {$pow: [2, '$$value']}}},
            local: {$let: {vars: {base: 0.5}, in: {$pow: ['$$base', 2]}}},
        }}]).toArray();
        assert.deepEqual(bound, [{mapped: [1, 2, 4], local: 0.25}]);
        await rows.insertOne({_id: 5, v: 0});
        await assert.rejects(rows.updateOne({_id: 5}, [{$set: {before: true}}, {$set: {r: {$pow: ['$v', -1]}}}]), error => error.code === 28764);
        assert.deepEqual(await rows.findOne({_id: 5}), {_id: 5, v: 0});
        await assert.rejects(rows.aggregate([{$match: {_id: 5}}, {$group: {_id: {$pow: ['$v', -1]}}}]).toArray(), error => error.code === 28764);
        await assert.rejects(rows.aggregate([{$group: {_id: {$pow: ['$v', -1]}}}]).toArray(), error => error.code === 5154201);
        observations.push({projected, selected, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node exponentials, decimal types, writes and cursor variables passed');
