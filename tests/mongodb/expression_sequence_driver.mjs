import assert from 'node:assert/strict';
import {MongoClient, Int32, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, promoteLongs: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_sequence_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, v: [new Int32(1), Long.fromNumber(2), null, {x: 3}], start: 0, end: 6, step: 2},
            {_id: 1, v: [], start: 2, end: -3, step: -2},
        ]);
        const expressions = {
            reversed: {$reverseArray: '$v'},
            joined: {$concatArrays: [[7], '$v', [8, 9]]},
            sequence: {$range: ['$start', '$end', '$step']},
        };
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: expressions}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.sequence), [[0, 2, 4], [2, 0, -2]]);
        assert.deepEqual(projected[0].reversed, [{x: 3}, null, Long.fromNumber(2), 1]);
        assert.deepEqual(projected[1].joined, [7, 8, 9]);
        const selected = await rows.find({$expr: {$eq: [{$arrayElemAt: [expressions.sequence, 0]}, 0]}},
            {projection: expressions}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        const grouped = await rows.aggregate([{$group: {_id: expressions.sequence, r: {$first: expressions.reversed}}},
            {$sort: {_id: 1}}]).toArray();
        assert.deepEqual(grouped.map(row => row._id), [[0, 2, 4], [2, 0, -2]]);
        assert.equal((await rows.updateMany({}, [{$set: expressions}])).modifiedCount, 2);
        const stored = await rows.find({}, {projection: {v: 0, start: 0, end: 0, step: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {x: [1, 2], r: {$reverseArray: {$concatArrays: ['$$x', [3]]}}},
        }).toArray();
        assert.deepEqual(bound, [{r: [3, 2, 1]}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$reverseArray: '$start'}}}]).toArray(), e => e.code === 34435);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$reverseArray: '$start'}}}}]).toArray(), e => e.code === 7158002);
        await assert.rejects(rows.aggregate([{$project: {r: {$range: [0, 2147483647]}}}]).toArray(), e => e.code === 146);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$range: ['$start', '$end', 0]}}}}]).toArray(), e => e.code === 7157717);
        const twoErrors = [{$divide: ['$start', 0]}, {$subtract: ['$v', 'x']}];
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$reverseArray: [twoErrors]}}}}]).toArray(), e => e.code === 7157720);
        observations.push([projected, selected, grouped, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node array concatenation, reversal and integer ranges passed');
