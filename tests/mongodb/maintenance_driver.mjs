// Local storage maintenance and temporary background policy changes.
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const options = {directConnection: true, retryWrites: false};
    const client = new MongoClient(`mongodb://${address}`, options);
    const strict = new MongoClient(`mongodb://${address}`, {
        ...options, serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('driver_maintenance');
    const admin = client.db('admin');
    const rows = db.collection('items');
    const background = async (autoCompact, extra = {}) => {
        const limit = Date.now() + 5000;
        for (;;) {
            try {
                return await admin.command({autoCompact, ...extra});
            } catch (error) {
                if (error.code !== 314 || Date.now() >= limit) throw error;
                await delay(25);
            }
        }
    };
    try {
        const hello = await admin.command({hello: 1});
        assert.equal(hello.setName, undefined);
        assert.notEqual(hello.msg, 'isdbgrid');
        await db.dropDatabase();
        const ns = db.databaseName + '.restore';
        const restored = db.collection('restore');
        const create = {op: 'c', ns: db.databaseName + '.$cmd', o: {create: 'restore'}};
        const insert = {op: 'i', ns, o: {_id: 1, value: 'old'}};
        const update = {op: 'u', ns, o2: {_id: 1}, o: {$v: 2, diff: {u: {value: 'new'}}}};
        const applyOps = [create, insert, update, {op: 'n', ns: '', o: {}}];
        for (let attempt = 0; attempt < 2; attempt++) {
            const reply = await admin.command({applyOps});
            assert.deepEqual(reply, {applied: 3, results: [true, true, true], ok: 1});
            assert.deepEqual(await restored.findOne(), {_id: 1, value: 'new'});
        }
        await assert.rejects(strict.db('admin').command({applyOps}), error => error.code === 323);
        const metadata = await db.listCollections({name: 'restore'}).next();
        const del = {op: 'd', ns, o: {_id: 1}, ui: metadata.info.uuid};
        assert.equal((await admin.command({applyOps: [del]})).applied, 1);
        assert.equal(await restored.countDocuments(), 0);
        await restored.drop();
        await rows.insertMany(Array.from({length: 32}, (_, i) => ({_id: i, tag: i * 10})));
        await rows.createIndex({tag: 1}, {unique: true, name: 'byTag'});
        const cursor = rows.find({}, {hint: 'byTag', batchSize: 1});
        assert.equal((await cursor.next())._id, 0);
        const request = {compact: 'items', freeSpaceTargetMB: 1};
        assert.equal((await db.command({...request, dryRun: true})).estimatedBytesFreed, 0);
        assert.equal((await db.command({...request, force: true})).bytesFreed, 0);
        assert.equal((await cursor.toArray()).length, 31);
        await assert.rejects(strict.db(db.databaseName).command(request), e => e.code === 323);
        await assert.rejects(db.command({autoCompact: true}), e => e.code === 13);
        try {
            await background(true, {freeSpaceTargetMB: 3});
            await background(true, {freeSpaceTargetMB: 3});
            await assert.rejects(background(true, {freeSpaceTargetMB: 2}), e => e.code === 2);
            await background(false);
            await background(true, {runOnce: true});
        } finally {
            await background(false);
        }
        await assert.rejects(rows.insertOne({_id: 42, tag: 300}), e => e.code === 11000);
        assert.equal((await admin.command({fsync: 1})).numFiles, 1);
        await assert.rejects(strict.db('admin').command({fsync: 1}), e => e.code === 323);
        try {
            for (const depth of [1, 2]) {
                assert.equal((await admin.command({fsync: 1, lock: true})).lockCount, depth);
            }
            const info = await admin.command({lockInfo: 1});
            assert(info.lockInfo.some(row => row.granted.some(r => r.clientInfo?.desc === 'fsyncLockWorker')));
            assert.equal((await admin.command({fsyncUnlock: 1})).lockCount, 1);
            assert.equal((await rows.findOne({tag: 20}, {maxTimeMS: 3000}))._id, 2);
            await assert.rejects(db.command({
                insert: 'items', documents: [{_id: 42, tag: 999}], maxTimeMS: 100,
            }), e => e.code === 50);
            assert.equal((await admin.command({fsyncUnlock: 1})).lockCount, 0);
        } finally {
            for (let i = 0; i < 2; ++i) {
                const release = await admin.command({fsyncUnlock: 1}).catch(e => {
                    if (e.code !== 20) throw e;
                });
                if (!release?.lockCount) break;
            }
        }
        assert.equal(await rows.countDocuments({}), 32);
        assert.equal((await db.command({validate: 'items', full: true})).valid, true);
        const capped = await db.createCollection('log', {capped: true, size: 2048, max: 3});
        await capped.createIndex({code: 1}, {unique: true});
        const input = [91, 7, 22, -1, 5].map((_id, code) => ({_id, code}));
        await capped.insertMany(input);
        assert.deepEqual(await capped.find().sort({$natural: 1}).batchSize(1).toArray(), input.slice(-3));
        await assert.rejects(capped.insertOne({_id: 30, code: 2}), e => e.code === 11000);
        await db.command({collMod: 'log', cappedMax: 1});
        assert.equal(await capped.countDocuments(), 3);
        await capped.insertOne(input[0]);
        assert.deepEqual(await capped.find().hint('code_1').toArray(), [input[0]]);
        assert.equal((await db.command({validate: 'log', full: true})).valid, true);
        const sample = db.collection('source');
        await sample.insertMany(input);
        await sample.createIndex({code: 1}, {unique: true});
        await db.command({cloneCollectionAsCapped: 'source', toCollection: 'copy', size: 68});
        assert.deepEqual(await db.collection('copy').find().toArray(), input.slice(-2));
        assert.deepEqual(await sample.find().sort({code: 1}).toArray(), input);
        await db.command({convertToCapped: 'source', size: 68});
        assert.deepEqual(await sample.find().toArray(), input.slice(-2));
        assert.deepEqual((await sample.listIndexes().toArray()).map(spec => spec.name), ['_id_']);
        assert.equal((await db.command({validate: 'source', full: true})).valid, true);
        await assert.rejects(strict.db(db.databaseName).command({profile: -1}), e => e.code === 323);
        assert.equal((await db.command({profile: 1, filter: {'command.comment': 'sample'}})).was, 0);
        await sample.findOne({}, {comment: 'ignore'});
        await sample.findOne({}, {comment: 'sample'});
        assert.equal((await db.command({profile: 0, filter: 'unset'})).was, 1);
        const history = db.collection('system.profile');
        assert.equal(await history.countDocuments(), 1);
        const entry = await history.findOne();
        assert.equal(entry.op, 'query');
        assert.equal(entry.nreturned, 1);
        assert.equal(entry.command.comment, 'sample');
        assert.ok(entry.ts instanceof Date && entry.millis >= 0);
        assert.ok(!('_id' in entry));
        assert.deepEqual(await history.listIndexes().toArray(), []);
    } finally {
        await db.dropDatabase();
        await client.close();
        await strict.close();
    }
}
console.log('Node profiling, capped collections, compaction and backup locks passed');
