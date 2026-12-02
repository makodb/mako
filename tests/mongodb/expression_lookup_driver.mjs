import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_lookup_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, a: [0, 1, 1], target: 1},
            {_id: 1, a: [], target: 1},
            {_id: 2, a: [[false]], target: [false]},
        ]);
        const fields = {
            all: {$allElementsTrue: ['$a']}, any: {$anyElementTrue: ['$a']},
            member: {$in: ['$target', '$a']}, index: {$indexOfArray: ['$a', '$target']},
        };
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, all: false, any: true, member: true, index: 1},
            {_id: 1, all: true, any: false, member: false, index: -1},
            {_id: 2, all: true, any: true, member: true, index: 0},
        ]);
        const bound = await rows.find({}, {let: {x: [0, 1, 0, 2]},
            projection: {_id: 1, r: {$indexOfArray: ['$$x', '$_id', 1]}}, batchSize: 1,
        }).sort({_id: 1}).toArray();
        assert.deepEqual(bound, [{_id: 0, r: 2}, {_id: 1, r: 1}, {_id: 2, r: 3}]);
        const grouped = await rows.aggregate([{$group: {_id: {$anyElementTrue: ['$a']}, n: {$sum: 1}}}, {$sort: {_id: 1}}]).toArray();
        assert.deepEqual(grouped, [{_id: false, n: 1}, {_id: true, n: 2}]);
        assert.equal((await rows.updateMany({}, [{$set: fields}])).modifiedCount, 3);
        const stored = await rows.find({}, {projection: {a: 0, target: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$anyElementTrue: ['$_id']}}}}]).toArray(), error => error.code === 7158300);
        await assert.rejects(rows.aggregate([{$project: {r: {$indexOfArray: [1, '$_id']}}}]).toArray(), error => error.code === 50809);
        await assert.rejects(rows.aggregate([{$project: {r: {$indexOfArray: ['$a', '$target', 1.5]}}}]).toArray(), error => error.code === 40096);
        observations.push([projected, bound, grouped, stored]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node array truth tests, membership and index lookup passed');
