import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_merge_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, a: {x: 1, y: 2}, b: {x: 3, z: null}, v: [{x: 1}, {x: 2, y: 3}]},
            {_id: 1, a: null, v: []}, {_id: 2},
        ]);
        const expr = {$mergeObjects: ['$a', '$missing', '$b']};
        const projected = await rows.aggregate([
            {$sort: {_id: 1}}, {$project: {r: expr, s: {$mergeObjects: '$v'}}},
        ], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, r: {x: 3, y: 2, z: null}, s: {x: 2, y: 3}},
            {_id: 1, r: {}, s: {}}, {_id: 2, r: {}, s: {}},
        ]);
        assert.deepEqual(Object.keys(projected[0].r), ['x', 'y', 'z']);
        const selected = await rows.find({$expr: {$eq: [{$mergeObjects: '$v'}, {x: 2, y: 3}]}}, {
            projection: {_id: 1, r: expr},
        }).toArray();
        assert.deepEqual(selected, [{_id: 0, r: projected[0].r}]);
        const updated = await rows.updateMany({}, [{$replaceWith: {$mergeObjects: [{default: 1}, '$$ROOT']}}]);
        assert.equal(updated.modifiedCount, 3);
        const stored = await rows.find({}, {projection: {_id: 1, default: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, [{_id: 0, default: 1}, {_id: 1, default: 1}, {_id: 2, default: 1}]);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {xs: [{x: 1}, {x: 2}], r: {$mergeObjects: '$$xs'}},
        }).toArray();
        assert.deepEqual(bound, [{r: {x: 2}}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$mergeObjects: ['$v', null]}}}]).toArray(),
            error => error.code === 40400);
        await assert.rejects(db.collection('missing').aggregate([{$project: {r: {$mergeObjects: 1}}}]).toArray(),
            error => error.code === 40400);
        observations.push([projected, selected, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node mergeObjects expressions passed');
