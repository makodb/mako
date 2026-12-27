import assert from 'node:assert/strict';
import { MongoClient, ServerApiVersion } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        const db = client.db('driver_explain_writes');
        try {
            await db.dropDatabase();
            const rows = db.collection('events');
            const docs = Array.from({length: 12}, (_, _id) => ({_id, n: _id + 1, k: _id % 3, x: [1, 2]}));
            await rows.insertMany(docs);
            await rows.createIndex({k: 1});
            const explain = async (body, verbosity = 'executionStats') =>
                (await db.command({explain: body, verbosity})).executionStats;
            const update = (q, u, extra = {}) => ({update: 'events', updates: [{q, u, ...extra}]});
            const change = {$inc: {n: 1}};
            const pending = await explain(update({_id: 4}, change));
            assert.equal(pending.executionStages.stage, 'EXPRESS_UPDATE');
            assert.equal(pending.executionStages.nWouldModify, 1);
            const noop = await explain(update({_id: 4}, {$set: {n: 5}}));
            assert.equal(noop.executionStages.nWouldModify, 0);
            const upsert = await explain(update({_id: 99}, change, {upsert: true}));
            assert.equal(upsert.executionStages.nWouldUpsert, 1);
            const removal = await explain({delete: 'events', deletes: [{q: {k: 2}, limit: 0}]});
            assert.equal(removal.executionStages.nWouldDelete, 4);
            assert.equal(removal.nReturned, 0);
            const selected = await explain({
                findAndModify: 'events', query: {}, sort: {k: -1}, remove: true, fields: {n: 1},
            });
            assert.equal(selected.nReturned, 1);
            assert.equal(selected.executionStages.inputStage.nWouldDelete, 1);
            const invalid = update({n: 3}, {$inc: {x: 1}});
            assert.equal(await explain(invalid, 'queryPlanner'), undefined);
            const failure = await explain(invalid);
            assert.equal(failure.executionSuccess, false);
            assert.equal(failure.errorCode, 14);
            assert.equal(failure.executionStages.nMatched, 0);
            const sorted = update({}, change, {sort: {k: -1}});
            if (strict) {
                await assert.rejects(explain(sorted), {code: 323});
            } else {
                assert.equal((await explain(sorted)).executionStages.inputStage.stage, 'LIMIT');
                const stats = await rows.aggregate([{$indexStats: {}}]).toArray();
                assert(stats.every(index => index.accesses.ops === 0));
            }
            await assert.rejects(explain({delete: 'events', deletes: [
                {q: {n: 1}, limit: 1}, {q: {n: 2}, limit: 1},
            ]}), {code: 16});
            await explain({update: 'missing', updates: [{q: {_id: 3}, u: change, upsert: true}]});
            assert.deepEqual((await db.listCollections().toArray()).map(c => c.name), ['events']);
            assert.deepEqual(await rows.find().sort({_id: 1}).toArray(), docs);
            const removed = await rows.findOneAndDelete({}, {sort: {k: -1}});
            assert.deepEqual(removed, docs[11]);
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node write plans, Stable API, simulated errors, reverse selection and unchanged data passed');
