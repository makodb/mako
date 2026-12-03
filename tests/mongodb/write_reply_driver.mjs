import assert from 'node:assert/strict';
import {Binary, MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, maxPoolSize: 1,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('write_reply_node');
    const rows = db.collection('rows');
    const fail = [{ $set: {r: 2} }, {$set: {failure: {$convert: {input: '$v', to: 'string', format: 'uuid'}}}}];
    const errors = Array.from({length: 3}, () => ({q: {_id: 0}, u: fail}));
    try {
        const result = [];
        for (const size of [524228, 524229]) {
            await rows.deleteMany({});
            await rows.insertOne({_id: 0, v: new Binary(Buffer.alloc(size, 0x61), 10), r: 0});
            const reply = await db.command({update: 'rows', updates: errors, ordered: false});
            const lengths = reply.writeErrors.map(error => Buffer.byteLength(error.errmsg));
            assert.deepEqual(reply.writeErrors.map(error => error.index), [0, 1, 2]);
            assert.deepEqual(lengths, size === 524228 ? [1048576, 1048576, 1048576] : [1048578, 1048578, 0]);
            assert.equal((await rows.findOne({_id: 0}, {projection: {r: 1}})).r, 0);
            result.push(lengths);
        }
        await assert.rejects(rows.bulkWrite(errors.map(op => ({updateOne: {filter: op.q, update: op.u}})), {ordered: false}),
            error => error.code === 241 && error.writeErrors.length === 3 && error.writeErrors[2].errmsg === '');
        for (const [size, count] of [[8396722, 1], [4202397, 2]]) {
            await rows.deleteMany({});
            await rows.insertMany([{_id: 0, v: new Binary(Buffer.alloc(size, 0x61)), r: 0}, {_id: 1, r: 0}]);
            const before = (await db.command({hello: 1})).connectionId;
            await assert.rejects(db.command({update: 'rows', updates: [
                ...errors.slice(0, count), {q: {_id: 1}, u: {$set: {r: 1}}}], ordered: false}),
                error => error.code === 10334);
            assert.equal((await db.command({hello: 1})).connectionId, before);
            const stored = await rows.find({}, {projection: {_id: 1, r: 1}}).sort({_id: 1}).toArray();
            assert.deepEqual(stored, [{_id: 0, r: 0}, {_id: 1, r: 1}]);
            result.push(stored);
        }
        for (const [size, count] of [[8396722, 1], [4202397, 2]]) {
            await rows.deleteMany({});
            await rows.insertMany([{_id: 0, v: new Binary(Buffer.alloc(size, 0x61)), r: 0}, {_id: 1, r: 0}]);
            for (const ordered of [false, true]) {
                await rows.updateOne({_id: 1}, {$set: {r: 0}});
                const before = (await db.command({hello: 1})).connectionId;
                await rows.bulkWrite([
                    ...errors.slice(0, count).map(op => ({updateOne: {filter: op.q, update: op.u}})),
                    {updateOne: {filter: {_id: 1}, update: {$set: {r: 1}}}},
                ], {ordered, writeConcern: {w: 0}});
                await db.command({ping: 1});
                assert.equal((await db.command({hello: 1})).connectionId, before);
                assert.equal((await rows.findOne({_id: 1})).r, ordered ? 0 : 1);
            }
        }
        observations.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node write reply bounds, truncation, rollback and unacknowledged ordering passed');
