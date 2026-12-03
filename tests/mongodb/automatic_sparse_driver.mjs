import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: false, deprecationErrors: true},
    });
    const strict = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    await strict.connect();
    const db = client.db('automatic_sparse_node');
    try {
        const rows = db.collection('rows');
        for (const aggregate of [false, true]) {
            for (const hint of [undefined, 'candidate']) {
                await db.dropDatabase();
                await rows.insertMany([{_id: 0, v: 0}, {_id: 1, k: null, v: 1},
                    {_id: 2, k: [null, 1], v: 2}, {_id: 3, k: [1, 2], v: 3}]);
                await rows.createIndex({k: 1}, {name: 'candidate', sparse: true});
                const filter = {k: {$exists: true, $eq: null}};
                const cursor = aggregate
                    ? rows.aggregate([{$match: filter}, {$sort: {k: 1}}, {$project: {_id: 1, v: 1}}], {batchSize: 1, ...(hint ? {hint} : {})})
                    : rows.find(filter, hint ? {hint} : {}).sort({k: 1}).project({_id: 1, v: 1}).batchSize(1);
                assert.deepEqual(await cursor.next(), {_id: 1, v: 1});
                await rows.updateMany({}, {$set: {v: 99}});
                assert.deepEqual(await cursor.next(), {_id: 2, v: 99});
                assert.equal(await cursor.next(), null);
                await cursor.close();
                assert.equal(await rows.countDocuments({k: null}, {hint: 'candidate'}), 2);
                assert.equal(await rows.countDocuments({k: null}), 3);
                await rows.createIndex({k: 1}, {name: 'ordinary'});
                const ordinary = rows.find({k: null}).sort({k: 1}).project({_id: 1, v: 1}).batchSize(1);
                assert.deepEqual(await ordinary.next(), {_id: 0, v: 99});
                await rows.updateMany({}, {$set: {v: 100}});
                // Null bounds on this multikey index require a blocking sort.
                assert.deepEqual(await ordinary.toArray(), [{_id: 1, v: 99}, {_id: 2, v: 99}]);
                await ordinary.close();
            }
        }
        for (const aggregate of [false, true]) {
            await db.dropDatabase();
            await rows.insertMany([{_id: 0, v: 0}, {_id: 1, k: null, v: 1},
                {_id: 2, k: 2, v: 2}, {_id: 3, k: 3, v: 3}]);
            const strictRows = strict.db(db.databaseName).collection('rows');
            await strictRows.createIndex({k: 1}, {name: 'candidate', sparse: true});
            const filter = {k: {$exists: true}};
            const cursor = aggregate
                ? strictRows.aggregate([{$match: filter}, {$sort: {k: 1}}, {$project: {_id: 1, v: 1}}], {batchSize: 1})
                : strictRows.find(filter).sort({k: 1}).project({_id: 1, v: 1}).batchSize(1);
            assert.deepEqual(await cursor.next(), {_id: 1, v: 1});
            await rows.updateMany({}, {$set: {v: 99}});
            assert.deepEqual(await cursor.toArray(), [{_id: 2, v: 2}, {_id: 3, v: 3}]);
            await cursor.close();
            await assert.rejects(strictRows.find(filter).hint('candidate').toArray(), {code: 2});
            await assert.rejects(strictRows.aggregate([{$match: filter}], {hint: {k: 1}}).toArray(), {code: 2});
            await assert.rejects(strictRows.countDocuments({}, {hint: 'candidate'}), {code: 2});
            assert.equal(await strictRows.countDocuments({}), 4);
            await strictRows.createIndex({k: 1}, {name: 'ordinary'});
            const ordinary = strictRows.find(filter).hint({k: 1}).sort({k: 1}).project({_id: 1, v: 1}).batchSize(1);
            assert.deepEqual(await ordinary.next(), {_id: 1, v: 99});
            await rows.updateMany({}, {$set: {v: 100}});
            assert.deepEqual(await ordinary.toArray(), [{_id: 2, v: 100}, {_id: 3, v: 100}]);
            await ordinary.close();
        }
    } finally {
        await db.dropDatabase();
        await client.close();
        await strict.close();
    }
}
console.log('Node sparse predicates, missing values, count hints and automatic index eligibility passed');
