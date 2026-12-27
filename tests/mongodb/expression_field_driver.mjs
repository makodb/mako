import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_field_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: {a: 1, b: 2}}, {_id: 1, v: {b: 3}}, {_id: 2, v: null}]);
        const fields = {
            got: {$getField: {field: 'a', input: '$v'}},
            set: {$setField: {field: 'a', input: '$v', value: '$_id'}},
            unset: {$unsetField: {field: 'a', input: '$v'}},
        };
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, got: 1, set: {a: 0, b: 2}, unset: {b: 2}},
            {_id: 1, set: {b: 3, a: 1}, unset: {b: 3}},
            {_id: 2, got: null, set: null, unset: null},
        ]);
        assert.deepEqual(Object.keys(projected[1].set), ['b', 'a']);
        const bound = await rows.find({}, {let: {key: 'a'}, projection: {_id: 1, r: {$getField: {field: '$$key', input: '$v'}}}, batchSize: 1}).sort({_id: 1}).toArray();
        assert.deepEqual(bound, [{_id: 0, r: 1}, {_id: 1}, {_id: 2, r: null}]);
        const restored = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0, r: {$setField: {
            field: 'a', input: {$unsetField: {field: 'a', input: '$v'}}, value: 9,
        }}}}]).toArray();
        assert.deepEqual(restored, [{r: {a: 9, b: 2}}]);
        assert.deepEqual(Object.keys(restored[0].r), ['a', 'b']);
        const grouped = await rows.aggregate([{$group: {_id: '$_id', r: {$first: {$getField: {field: 'b', input: '$v'}}}}}, {$sort: {_id: 1}}]).toArray();
        assert.deepEqual(grouped, [{_id: 0, r: 2}, {_id: 1, r: 3}, {_id: 2, r: null}]);
        assert.equal((await rows.updateMany({}, [{$set: fields}])).modifiedCount, 3);
        const stored = await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        await assert.rejects(rows.aggregate([{$project: {r: {$setField: {field: '$$key', input: '$v', value: 1}}}}], {let: {key: 'a'}}).toArray(), error => error.code === 4161108);
        await assert.rejects(rows.aggregate([{$project: {r: {$setField: {field: {$cond: [true, 'a', 'b']}, input: '$v', value: 1}}}}]).toArray(), error => error.code === 4161106);
        await assert.rejects(rows.aggregate([{$project: {r: {$setField: {field: 'bad\0key', input: '$v', value: 1}}}}]).toArray(), error => error.code === 9534700);
        const deferred = await rows.aggregate([{$project: {_id: 0, r: {$cond: [true, 1, {$getField: {field: {$divide: [1, 0]}, input: '$v'}}]}}}]).toArray();
        assert.deepEqual(deferred, [{r: 1}, {r: 1}, {r: 1}]);
        observations.push([projected, bound, restored, grouped, stored, deferred]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node literal field access, mutation, removal and restored field order passed');
