import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_sort_array_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: [3, 1, 2]}, {_id: 1, v: []}, {_id: 2, v: null}]);
        const sorted = {$sortArray: {input: '$v', sortBy: -1}};
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: sorted}}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [{_id: 0, r: [3, 2, 1]}, {_id: 1, r: []}, {_id: 2, r: null}]);
        const fields = await rows.aggregate([{$match: {_id: 0}}, {$project: {r: {$sortArray: {
            input: {$literal: [{a: {b: 4}, 'a.b': 1}, {a: {b: 2}}, {a: {b: 3}}]}, sortBy: {'a.b': 1},
        }}}}]).toArray();
        assert.deepEqual(fields, [{_id: 0, r: [{a: {b: 4}, 'a.b': 1}, {a: {b: 2}}, {a: {b: 3}}]}]);
        const cursors = [100, 200].map(owner => rows.find({}, {
            let: {owner}, projection: {_id: 1, r: {$sortArray: {input: ['$$owner', '$_id', -1], sortBy: 1}}},
            sort: {_id: 1}, batchSize: 1,
        }));
        const interleaved = [];
        for (let index = 0; index < 3; index++) {
            for (let cursor = 0; cursor < cursors.length; cursor++) {
                const row = await cursors[cursor].next();
                assert.deepEqual(row, {_id: index, r: [-1, index, 100*(cursor+1)]});
                interleaved.push(row);
            }
        }
        await Promise.all(cursors.map(c => c.close()));
        await rows.updateMany({}, [{$set: {v: sorted}}]);
        const stored = await rows.find({}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, [{_id: 0, v: [3, 2, 1]}, {_id: 1, v: []}, {_id: 2, v: null}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$sortArray: {input: '$v', sortBy: 0}}}}]).toArray(), error => error.code === 2942506);
        observations.push([actual, fields, interleaved, stored]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node array sorting, compound paths, writes and cursor bindings passed');
