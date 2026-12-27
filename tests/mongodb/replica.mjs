import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const [address, setName, cycle, members] = process.argv.slice(2);
const client = new MongoClient(`mongodb://${address}/?replicaSet=${setName}`, {
    monitorCommands: true, serverSelectionTimeoutMS: 15000,
});
const numbered = [];
const outputMembers = [];
client.on('commandStarted', event => {
    if (event.commandName === 'aggregate' && event.command.comment === 'replica output') {
        outputMembers.push(event.address);
    }
    if (['insert', 'update', 'delete', 'findAndModify', 'bulkWrite'].includes(event.commandName)) {
        numbered.push([event.commandName, event.command.txnNumber != null]);
    }
});
try {
    await client.connect();
    const admin = client.db('admin');
    const hello = await admin.command({hello: 1});
    assert.equal(hello.primary, hello.me);
    assert.equal(hello.setName, setName);
    assert.equal(hello.isWritablePrimary, true);
    assert.deepEqual([...hello.hosts].sort(), (members ?? address).split(',').sort());
    if (members) {
        const secondary = await admin.command({hello: 1}, {readPreference: 'secondary'});
        assert.equal(secondary.secondary, true);
        assert.notEqual(secondary.me, hello.me);
        assert.equal(secondary.primary, hello.me);
        assert.deepEqual(await client.db('group').collection('rows').findOne(
            {_id: 1}, {readPreference: 'secondary'}), {_id: 1, n: cycle === 'start' ? 0 : 1});
        const group = client.db('group');
        const target = 'node_output';
        const stage = cycle === 'start' ? {$out: target} : {$merge: target};
        const result = await group.collection('rows').aggregate([stage], {
            comment: 'replica output', readPreference: 'secondary',
            writeConcern: {w: 3, wtimeoutMS: 15000},
        }).toArray();
        assert.deepEqual(result, []);
        assert.equal(outputMembers.length, 1);
        assert.ok(hello.hosts.includes(outputMembers[0]));
        assert.notEqual(outputMembers[0], hello.me);
        assert.deepEqual(await group.collection(target).findOne({_id: 1}),
            {_id: 1, n: cycle === 'start' ? 0 : 1});
    } else {
        assert.equal(hello.primary, address);
    }
    const db = client.db('discovery');
    const rows = db.collection('node');
    if (cycle === 'start') {
        const result = await rows.insertMany([{_id: 1, n: 10}, {_id: 2, n: 20}]);
        assert.equal(result.insertedCount, 2);
        assert.equal((await rows.updateOne({_id: 2}, {$inc: {n: 1}})).modifiedCount, 1);
        const old = await rows.findOneAndUpdate({_id: 2}, {$inc: {n: 2}});
        assert.equal(old.n, 21);
        const batch = await client.bulkWrite([
            {namespace: 'discovery.node', name: 'updateOne', filter: {_id: 2}, update: {$inc: {n: -2}}},
            {namespace: 'discovery.node_bulk', name: 'insertOne', document: {_id: 3, n: 8}},
        ], {verboseResults: true});
        assert.equal(batch.insertedCount, 1);
        assert.equal(batch.modifiedCount, 1);
        assert.equal((await db.collection('node_bulk').deleteOne({_id: 3})).deletedCount, 1);
        assert.deepEqual(numbered, ['insert', 'update', 'findAndModify', 'bulkWrite', 'delete'].map(k => [k, true]));
    }
    const values = await rows.find().sort({_id: 1}).batchSize(1).toArray();
    assert.deepEqual(values, [{_id: 1, n: 10}, {_id: 2, n: 21}]);
    const changes = db.collection('node_txn');
    if (cycle === 'start') {
        await changes.insertMany([{_id: 1, n: 5}, {_id: 2, n: 10}]);
        await client.withSession(async session => {
            let calls = 0;
            await session.withTransaction(async () => {
                assert.ok(++calls <= 2);
                const prior = await changes.findOne({_id: 1}, {session});
                if (calls === 1) {
                    assert.equal(prior.n, 5);
                    await changes.updateOne({_id: 1}, {$inc: {n: 2}});
                } else {
                    assert.equal(prior.n, 7);
                }
                await changes.updateOne({_id: 1}, {$inc: {n: 3}}, {session});
                await changes.insertOne({_id: 3, n: 6}, {session});
                assert.equal(await changes.findOne({_id: 3}), null);
                const inside = await changes.find({}, {session}).sort({_id: 1}).batchSize(1).toArray();
                assert.deepEqual(inside.map(r => r.n), [10, 10, 6]);
            }, {readConcern: {level: 'snapshot'}, writeConcern: {w: 'majority'}});
            assert.equal(calls, 2);
            session.startTransaction();
            assert.equal((await changes.deleteMany({}, {session})).deletedCount, 3);
            assert.equal(await changes.countDocuments({}, {session}), 0);
            await session.abortTransaction();
            assert.equal(await changes.countDocuments({}, {session}), 3);
        });
        await client.withSession({snapshot: true}, async session => {
            const first = await changes.findOne({_id: 3}, {session});
            await changes.updateOne({_id: 3}, {$inc: {n: 4}});
            assert.deepEqual(await changes.findOne({_id: 3}, {session}), first);
            const batch = await changes.find({}, {session}).sort({_id: 1}).batchSize(1).toArray();
            assert.deepEqual(batch.map(r => r.n), [10, 10, 6]);
        });
    }
    const after = await changes.find().sort({_id: 1}).toArray();
    assert.deepEqual(after.map(r => r.n), [10, 10, 10]);
    const watched = db.collection('events_' + cycle);
    const options = {maxAwaitTimeMS: 75, batchSize: 1, fullDocument: 'updateLookup'};
    const live = watched.watch([], options);
    const seen = [];
    try {
        // The driver sends aggregate lazily when the first result is requested.
        assert.equal(await live.tryNext(), null);
        const initial = live.resumeToken;
        assert.equal(typeof initial._data, 'string');
        await watched.insertOne({_id: 1, n: 2});
        const inserted = await live.next();
        assert.equal(inserted.operationType, 'insert');
        assert.deepEqual(inserted.documentKey, {_id: 1});
        assert.deepEqual(inserted._id, live.resumeToken);
        seen.push(inserted.operationType);
        await watched.updateOne({_id: 1}, {$inc: {n: 1}});
        const update = await live.next();
        assert.equal(update.operationType, 'update');
        assert.equal(update.fullDocument.n, 3);
        assert.deepEqual(update.updateDescription.updatedFields, {n: 3});
        const resumed = watched.watch([], {...options, resumeAfter: inserted._id});
        try {
            assert.deepEqual(await resumed.next(), update);
            seen.push(update.operationType);
            await watched.drop();
            const dropped = await resumed.next();
            const terminal = await resumed.next();
            assert.equal(dropped.operationType, 'drop');
            assert.equal(terminal.operationType, 'invalidate');
            seen.push(dropped.operationType, terminal.operationType);
            const following = watched.watch([{$match: {operationType: 'insert'}}],
                {...options, startAfter: terminal._id});
            try {
                await watched.insertOne({_id: 9});
                assert.equal((await following.next()).fullDocument._id, 9);
            } finally {
                await following.close();
            }
        } finally {
            await resumed.close();
        }
    } finally {
        await live.close();
    }
    console.log(JSON.stringify({values, after, seen}));
} finally {
    await client.close();
}
