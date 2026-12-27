import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_conversion_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, obj: {b: [1], a: 2}, pairs: [['a', 1], ['b', 2], ['a', 3]]},
            {_id: 1, obj: {}, pairs: []},
            {_id: 2, obj: null, pairs: null},
        ]);
        const fields = {array: {$objectToArray: ['$obj']}, object: {$arrayToObject: ['$pairs']}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, array: [{k: 'b', v: [1]}, {k: 'a', v: 2}], object: {a: 3, b: 2}},
            {_id: 1, array: [], object: {}},
            {_id: 2, array: null, object: null},
        ]);
        assert.deepEqual(Object.keys(projected[0].object), ['a', 'b']);
        const bound = await rows.find({}, {let: {key: 'x'},
            projection: {_id: 1, r: {$arrayToObject: [[['$$key', '$_id'], ['y', 4]]]}}, batchSize: 1,
        }).sort({_id: 1}).toArray();
        assert.deepEqual(bound, [0, 1, 2].map(id => ({_id: id, r: {x: id, y: 4}})));
        const grouped = await rows.aggregate([{$group: {_id: '$_id', r: {$first: {$arrayToObject: ['$pairs']}}}}, {$sort: {_id: 1}}]).toArray();
        assert.deepEqual(grouped, [{_id: 0, r: {a: 3, b: 2}}, {_id: 1, r: {}}, {_id: 2, r: null}]);
        assert.equal((await rows.updateMany({}, [{$set: fields}])).modifiedCount, 3);
        const stored = await rows.find({}, {projection: {obj: 0, pairs: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        await rows.updateOne({_id: 0}, {$set: {pairs: [{v: 1, k: 'x'}]}});
        assert.deepEqual(await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0, r: {$arrayToObject: ['$pairs']}}}]).toArray(), [{r: {x: 1}}]);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$arrayToObject: ['$pairs']}}}}]).toArray(), error => error.code === 5153212);
        await assert.rejects(rows.aggregate([{$project: {r: {$objectToArray: ['$_id']}}}]).toArray(), error => error.code === 40390);
        await assert.rejects(rows.aggregate([{$project: {r: {$arrayToObject: [[['bad\0key', 1]]]}}}]).toArray(), error => error.code === 4940400);
        observations.push([projected, bound, grouped, stored]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node object/array conversions, ordered replacement and cursor variables passed');
