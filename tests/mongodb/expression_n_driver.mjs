import assert from 'node:assert/strict';
import {MongoClient, Long, ServerApiVersion} from 'mongodb';

const observations = [];
const operators = ['$firstN', '$lastN', '$minN', '$maxN'];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_n_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, v: [null, 3, 1, 2], n: 2}, {_id: 1, v: [7], n: 1},
            {_id: 2, v: [], n: 100}, {_id: 3, v: [null, null], n: 1},
        ]);
        const result = Object.fromEntries(operators.map(op => [op.slice(1), {[op]: {input: '$v', n: '$n'}}]));
        const projected = await rows.aggregate([
            {$sort: {_id: 1}}, {$project: {r: result}},
        ], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [
            {_id: 0, r: {firstN: [null, 3], lastN: [1, 2], minN: [1, 2], maxN: [3, 2]}},
            {_id: 1, r: {firstN: [7], lastN: [7], minN: [7], maxN: [7]}},
            {_id: 2, r: {firstN: [], lastN: [], minN: [], maxN: []}},
            {_id: 3, r: {firstN: [null], lastN: [null], minN: [], maxN: []}},
        ]);
        const selected = await rows.find({$expr: {$eq: [{$minN: {input: '$v', n: 1}}, [1]]}}, {
            projection: {_id: 1, r: {$lastN: {input: '$v', n: 2}}},
        }).toArray();
        assert.deepEqual(selected, [{_id: 0, r: [1, 2]}]);
        const updated = await rows.updateMany({}, [{$set: {r: result}}]);
        assert.equal(updated.modifiedCount, 4);
        const stored = await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0,
            r: {$firstN: {input: '$v', n: '$$n'}},
        }}], {let: {n: Long.MAX_VALUE}}).toArray();
        assert.deepEqual(bound, [{r: [null, 3, 1, 2]}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$firstN: {n: 0, input: {$size: 1}}}}}]).toArray(),
            error => error.code === 5787908);
        await assert.rejects(rows.aggregate([{$project: {r: {$firstN: {n: 1, input: null}}}}]).toArray(),
            error => error.code === 5788200);
        observations.push([projected, selected, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node firstN, lastN, minN and maxN expressions passed');
