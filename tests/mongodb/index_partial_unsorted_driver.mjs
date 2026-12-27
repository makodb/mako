import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('index_partial_unsorted_node');
    const rows = db.collection('rows');
    const result = [];
    try {
        for (const kind of ['find', 'aggregate']) {
            await db.dropDatabase();
            await rows.insertMany([
                {_id: 1, k: 3, n: 1, v: 3},
                {_id: 2, k: 2, n: 1, v: 2},
                {_id: 3, k: 1, n: 1, v: 1},
                {_id: 0, k: 0, n: 0, v: 0},
            ]);
            await rows.createIndex({k: 1}, {
                name: 'candidate', partialFilterExpression: {n: 1},
            });
            const query = {k: {$gte: 1}, n: 1};
            const projection = {_id: 1, v: 1};
            const cursor = kind === 'find'
                ? rows.find(query, {projection, batchSize: 1})
                : rows.aggregate([{$match: query}, {$project: projection}], {batchSize: 1});
            result.push(await cursor.next());
            await rows.updateMany({}, {$set: {v: 99}});
            result.push(await cursor.toArray());
            await cursor.close();
            const complete = await rows.find({}, {projection: {_id: 1}}).sort({_id: 1}).toArray();
            assert.deepEqual(complete, [{_id: 0}, {_id: 1}, {_id: 2}, {_id: 3}]);
        }
        observations.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
assert.deepEqual(observations[1], [
    {_id: 3, v: 1}, [{_id: 2, v: 99}, {_id: 1, v: 99}],
    {_id: 3, v: 1}, [{_id: 2, v: 99}, {_id: 1, v: 99}],
]);
console.log('Node automatic unsorted partial-index reads and cursor updates passed');
