import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('index_hashed_node');
    const result = [];
    try {
        for (const key of [{k: 'hashed'}, {p: 1, k: 'hashed'}, {k: 'hashed', p: -1}, {_id: 'hashed'}]) {
            for (const options of [{}, {sparse: true}, {partialFilterExpression: {m: 1}}]) {
                await db.dropDatabase();
                const rows = db.collection('rows');
                await rows.insertMany([
                    {_id: 0, p: 0, m: 1, v: 0},
                    {_id: 1, k: 2.1, p: 1, m: 1, v: 1},
                    {_id: 2, k: 2.9, p: 0, m: 1, v: 2},
                    {_id: 3, k: 2.1, p: 1, m: 1, v: 3},
                    {_id: 4, k: 2.1, p: 0, m: 0, v: 4},
                ]);
                await rows.createIndex(key, {name: 'candidate', ...options});
                const query = {k: 2.1, m: 1};
                const found = await rows.find(query, {hint: key, sort: {_id: 1}}).toArray();
                assert.deepEqual(found.map(row => row._id), [1, 3]);
                const count = await rows.countDocuments(query, {hint: 'candidate'});
                assert.equal(count, 2);
                const distinct = await rows.distinct('k', {k: {$in: [2.1, 2.9]}, m: 1}, {hint: key});
                const cursor = rows.find(query, {hint: key, batchSize: 1});
                const first = await cursor.next();
                await rows.updateMany({}, {$set: {v: 99}});
                const rest = await cursor.toArray();
                await cursor.close();
                await rows.updateOne({_id: 1}, {$set: {k: 8}});
                const moved = await rows.find({k: 8, m: 1}, {hint: key, sort: {_id: 1}}).toArray();
                result.push({key, options, found, count, distinct, first, rest, moved});
            }
        }
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, k: 2.1}, {_id: 2, k: 2.9}]);
        await rows.createIndex({k: 'hashed'}, {name: 'candidate'});
        await db.command({collMod: 'rows', index: {name: 'candidate', prepareUnique: true}});
        await assert.rejects(rows.insertOne({_id: 3, k: 2.2}), error => error.code === 11000);
        await assert.rejects(db.command({collMod: 'rows', index: {name: 'candidate', unique: true}, dryRun: true}), error => error.code === 359);
        await rows.deleteOne({_id: 2});
        assert.equal((await db.command({collMod: 'rows', index: {name: 'candidate', unique: true}, dryRun: true})).ok, 1);
        await assert.rejects(db.command({collMod: 'rows', index: {name: 'candidate', unique: true}}), error => error.code === 16764);
        await assert.rejects(rows.insertOne({_id: 4, k: []}), error => error.code === 16766);
        result.push({indexes: await rows.listIndexes().toArray(), rows: await rows.find().sort({_id: 1}).toArray()});
        observations.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node hashed indexes, key-pattern hints, collision filtering, cursor updates and uniqueness preparation passed');
