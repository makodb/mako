import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('automatic_sort_node');
    try {
        const rows = db.collection('rows');
        const result = [];
        for (const aggregate of [false, true]) {
            await db.dropDatabase();
            await rows.insertMany([{_id: 3, k: [3, 13], n: 0}, {_id: 1, k: [1, 11], n: 1}, {_id: 2, k: [2, 12], n: 1}]);
            await rows.createIndex({k: 1}, {name: 'candidate'});
            const filter = {$expr: {$gt: [{$divide: [1, '$n']}, 0]}};
            const cursor = aggregate
                ? rows.aggregate([{$match: filter}, {$sort: {k: 1}}, {$project: {_id: 1, n: 1}}], {batchSize: 1})
                : rows.find(filter).sort({k: 1}).project({_id: 1, n: 1}).batchSize(1);
            assert.deepEqual(await cursor.next(), {_id: 1, n: 1});
            await rows.updateOne({_id: 2}, {$set: {n: 2}});
            assert.deepEqual(await cursor.next(), {_id: 2, n: 2});
            await assert.rejects(cursor.next(), error => error.code === 2 && error.message === "Executor error during getMore :: caused by :: can't $divide by zero");
            await cursor.close();
        }
        await db.dropDatabase();
        await rows.insertMany(Array.from({length: 12}, (_, i) => ({_id: 12 - i, n: i % 2, k: 12 - i, v: 1})));
        await rows.createIndex({n: 1, k: 1}, {name: 'candidate'});
        const merged = rows.find({n: {$in: [0, 1]}}).sort({k: 1}).project({_id: 1, v: 1}).batchSize(1).skip(1).limit(3);
        result.push(await merged.next());
        await rows.updateMany({}, {$set: {v: 99}});
        result.push(await merged.toArray());
        await merged.close();
        const active = rows.find({n: 1}).sort({k: 1}).batchSize(1);
        await active.next();
        await rows.dropIndex('candidate');
        await rows.createIndex({n: 1, k: 1}, {name: 'candidate'});
        await assert.rejects(active.next(), error => error.code === 175);
        await active.close();
        observations.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node automatic sorted scans, merged ranges, streaming errors and index identity passed');
