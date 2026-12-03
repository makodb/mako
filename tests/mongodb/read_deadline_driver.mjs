import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observed = [];
const sleep = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, monitorCommands: true,
        appName: 'read-deadline-driver',
    });
    const commands = [];
    client.on('commandStarted', event => commands.push(event.command));
    await client.connect();
    const db = client.db('read_deadline_driver');
    const rows = db.collection('rows');
    const result = [];
    try {
        await db.dropDatabase();
        await rows.insertMany(Array.from({length: 3}, (_, i) => ({_id: i, n: i, work: i ? 5000000 : 0})));
        result.push(await rows.estimatedDocumentCount({maxTimeMS: 60000}));
        result.push(await rows.countDocuments({}, {maxTimeMS: 60000}));
        result.push(await rows.distinct('n', {}, {maxTimeMS: 60000}));
        const cheap = rows.find({}, {maxTimeMS: 100, batchSize: 1, hint: '_id_', comment: 'node-read-idle'});
        const ids = [];
        for await (const row of cheap) {
            ids.push(row._id);
            await sleep(200);
        }
        assert.deepEqual(ids, [0, 1, 2]);
        result.push(ids);
        const expression = {$reduce: {input: {$range: [0, '$work']}, initialValue: 0,
            in: {$add: ['$$value', 1]}}};
        const filter = {$expr: {$gte: [expression, 0]}};
        const cursor = rows.find(filter, {maxTimeMS: 100, batchSize: 1, hint: '_id_',
            comment: 'node-read-expire'});
        assert.equal((await cursor.next())._id, 0);
        await sleep(200);
        await assert.rejects(cursor.next(), error => error instanceof MongoServerError && error.code === 50);
        await cursor.close();
        await assert.rejects(rows.aggregate([{$match: filter}], {maxTimeMS: 100,
            comment: 'node-aggregate-expire'}).toArray(), error => error instanceof MongoServerError && error.code === 50);
        assert.ok(commands.some(command => command.find === 'rows' && command.maxTimeMS === 100));
        const continuations = commands.filter(command => command.getMore);
        assert.ok(continuations.length >= 2);
        assert.ok(continuations.every(command => !Object.hasOwn(command, 'maxTimeMS')));
        assert.equal(await rows.countDocuments({}), 3);
        observed.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node read deadlines, idle cursors, deferred expiration and count options passed');
