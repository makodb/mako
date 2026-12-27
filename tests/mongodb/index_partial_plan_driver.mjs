import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('index_partial_plan_node');
    const rows = db.collection('rows');
    try {
        for (const kind of ['find', 'aggregate']) {
            await db.dropDatabase();
            await rows.insertMany([
                {_id: 3, k: 3, n: 3, v: 3},
                {_id: 2, k: 2, n: 2, v: 2},
                {_id: 1, k: 1, n: 1, v: 1},
                {_id: 0, k: 0, v: 0},
            ]);
            await rows.createIndex({k: 1}, {
                name: 'candidate', partialFilterExpression: {n: {$exists: true}},
            });
            const query = {n: {$gt: 0}};
            const projection = {_id: 1, v: 1};
            const cursor = kind === 'find'
                ? rows.find(query, {projection, batchSize: 1}).sort({k: 1})
                : rows.aggregate([{$match: query}, {$sort: {k: 1}}, {$project: projection}], {batchSize: 1});
            assert.deepEqual(await cursor.next(), {_id: 1, v: 1});
            await rows.updateMany({}, {$set: {v: 99}});
            assert.deepEqual(await cursor.toArray(), [{_id: 2, v: 99}, {_id: 3, v: 99}]);
            const complete = kind === 'find'
                ? await rows.find({}, {projection: {_id: 1}}).sort({k: 1}).toArray()
                : await rows.aggregate([{$sort: {k: 1}}, {$project: {_id: 1}}]).toArray();
            assert.deepEqual(complete, [{_id: 0}, {_id: 1}, {_id: 2}, {_id: 3}]);
        }
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node automatic partial-index eligibility, cursor updates and complete reads passed');
