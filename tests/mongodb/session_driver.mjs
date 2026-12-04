import assert from 'node:assert/strict';
import {MongoClient, BSON, MongoExpiredSessionError} from 'mongodb';

const identity = sid => BSON.serialize(sid).toString('hex');
const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: true, monitorCommands: true,
    });
    const events = [];
    client.on('commandStarted', event => events.push({
        name: event.commandName,
        sid: event.command.lsid && identity(event.command.lsid),
        transaction: event.command.txnNumber !== undefined,
        ending: (event.command.endSessions ?? []).map(identity),
    }));
    await client.connect();
    const db = client.db('session_node');
    const rows = db.collection('rows');
    const outcome = [];
    const seen = new Set();
    try {
        await db.dropDatabase();
        const hello = await client.db('admin').command({hello: 1});
        assert.equal(hello.logicalSessionTimeoutMinutes, 30);
        await rows.insertMany(Array.from({length: 6}, (_, n) => ({_id: n, n})));
        let before = events.length;
        assert.deepEqual((await rows.find({}, {batchSize: 1}).sort({_id: 1}).toArray()).map(row => row._id), [0,1,2,3,4,5]);
        const implicit = events.slice(before).filter(event => ['find','getMore'].includes(event.name));
        assert.ok(implicit.length > 1 && implicit[0].sid);
        assert.ok(implicit.every(event => event.sid === implicit[0].sid));
        assert.equal((await db.command({planCacheClear: 'rows'})).ok, 1);
        assert.ok(events.filter(event => ['insert','find','getMore','planCacheClear'].includes(event.name)).every(event => event.sid && !event.transaction));
        outcome.push('implicit cursor session and standalone retry behavior');
        const first = client.startSession({causalConsistency: true});
        const second = client.startSession();
        try {
            before = events.length;
            await rows.createIndex({n: 1}, {name: 'n_idx', session: first});
            assert.equal((await db.command({planCacheClear: 'rows', query: {n: 1}, maxTimeMS: 60000}, {session: first})).ok, 1);
            assert.equal((await rows.updateOne({_id: 0}, {$inc: {n: 10}}, {session: first})).modifiedCount, 1);
            assert.equal((await db.listCollections({}, {session: first}).toArray()).length, 1);
            assert.equal((await rows.listIndexes({session: first}).toArray()).length, 2);
            assert.equal((await rows.aggregate([{$sort: {_id: 1}}], {batchSize: 1, session: first}).toArray()).length, 6);
            assert.ok(events.slice(before).every(event => event.sid === identity(first.id)));
            outcome.push('explicit catalog, write and aggregate session');
            const a = rows.find({}, {session: first, batchSize: 1}).sort({_id: 1});
            const b = rows.find({}, {session: second, batchSize: 1}).sort({_id: -1});
            assert.equal((await a.next())._id, 0);
            assert.equal((await b.next())._id, 5);
            assert.equal((await a.next())._id, 1);
            assert.equal((await b.next())._id, 4);
            await a.close(); await b.close();
            outcome.push('interleaved sessions');
            first.startTransaction();
            await assert.rejects(rows.insertOne({_id: 99}, {session: first}), error => {
                assert.equal(error.message, 'This MongoDB deployment does not support retryable writes. Please add retryWrites=false to your connection string.');
                assert.equal(error.originalError?.code, 20);
                assert.equal(error.originalError.codeName, 'IllegalOperation');
                assert.equal(error.originalError.message, 'Transaction numbers are only allowed on a replica set member or mongos');
                outcome.push([error.message, error.originalError.code, error.originalError.codeName, error.originalError.message]);
                return true;
            });
            await first.abortTransaction();
            assert.equal(await rows.findOne({_id: 99}), null);
            outcome.push('standalone transaction rejected before mutation');
        } finally {
            await first.endSession(); await second.endSession();
        }
        before = events.length;
        await assert.rejects(rows.findOne({}, {session: first}), MongoExpiredSessionError);
        assert.equal(events.length, before);
        outcome.push('ended session rejected locally');
        for (const event of events) if (event.sid) seen.add(event.sid);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
    const ended = new Set(events.flatMap(event => event.ending));
    assert.ok(seen.size > 1 && [...seen].every(sid => ended.has(sid)));
    outcome.push('client close ends pooled sessions');
    results.push(outcome);
}
assert.deepEqual(results[0], results[1]);
console.log('Node implicit and explicit sessions, cursor ownership, standalone transaction rejection and pooled-session cleanup passed');
