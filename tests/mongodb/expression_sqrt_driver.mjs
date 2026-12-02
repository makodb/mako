import assert from 'node:assert/strict';
import {MongoClient, Decimal128, Double, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_sqrt_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 4}, {_id: 1, v: Decimal128.fromString('2')},
            {_id: 2, v: Decimal128.fromString('1.00')}, {_id: 3, v: new Double(-0)}, {_id: 4, v: null}]);
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$sqrt: '$v'}}}], {batchSize: 1}).toArray();
        assert.equal(projected[0].r, 2);
        assert.equal(projected[1].r.toString(), '1.414213562373095048801688724209698');
        assert.equal(projected[2].r.toString(), '1.0');
        assert(Object.is(projected[3].r, -0));
        assert.equal(projected[4].r, null);
        const selected = await rows.find({$expr: {$eq: [{$sqrt: '$v'}, 2]}}, {projection: {r: {$sqrt: '$v'}}}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        const updated = await rows.updateMany({}, [{$set: {r: {$sqrt: '$v'}}}]);
        assert.equal(updated.modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray(), projected);
        const first = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$sqrt: '$$x'}}}], {let: {x: 9}, batchSize: 1});
        const second = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$sqrt: '$$x'}}}], {let: {x: 16}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [3, 4, 3, 4]);
        await first.close(); await second.close();
        const extremes = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            tiny: {$sqrt: Decimal128.fromString('1E-6176')}, huge: {$sqrt: Long.MAX_VALUE}}}]).toArray();
        assert.equal(extremes[0].tiny.toString(), '1E-3088');
        assert.equal(extremes[0].huge, 3037000499.97605);
        await rows.insertOne({_id: 5, v: -1});
        await assert.rejects(rows.updateOne({_id: 5}, [{$set: {before: true}}, {$set: {r: {$sqrt: '$v'}}}]),
            error => error.code === 28714);
        assert.deepEqual(await rows.findOne({_id: 5}), {_id: 5, v: -1});
        await assert.rejects(rows.aggregate([{$group: {_id: {$sqrt: '$v'}}}]).toArray(),
            error => error.code === 7157710);
        observations.push([projected, selected, cursors, extremes]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node square roots, decimal cohorts, writes and cursor variables passed');
