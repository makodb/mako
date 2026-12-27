import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}/?directConnection=true`, {monitorCommands: true});
    const commands = [];
    client.on('commandStarted', event => commands.push(event.command));
    const db = client.db('node_read_concern');
    try {
        await db.dropDatabase();
        await db.collection('rows').insertMany([0, 1, 2, 3].map(_id => ({_id, n: _id})));
        const result = [];
        for (const level of ['local', 'available', 'majority']) {
            const rows = client.db(db.databaseName, {readConcern: {level}}).collection('rows');
            const session = client.startSession({causalConsistency: false});
            try {
                const found = await rows.find({}, {hint: '_id_', batchSize: 1, session}).toArray();
                const aggregate = await rows.aggregate([], {hint: '_id_', batchSize: 1, session}).toArray();
                assert.deepEqual(found.map(row => row._id), [0, 1, 2, 3]);
                assert.deepEqual(aggregate, found);
                assert.equal(await rows.estimatedDocumentCount(), 4);
                assert.equal(await rows.countDocuments({}), 4);
                assert.deepEqual(await rows.distinct('n'), [0, 1, 2, 3]);
                result.push(found);
            } finally {
                await session.endSession();
            }
        }
        const snapshot = db.collection('rows', {readConcern: {level: 'snapshot'}});
        await assert.rejects(snapshot.find({}).toArray(), error => error instanceof MongoServerError && error.code === 123);
        await assert.rejects(snapshot.countDocuments({}), error => error instanceof MongoServerError && error.code === 123);
        await assert.rejects(snapshot.estimatedDocumentCount(), error => error instanceof MongoServerError && error.code === 72);
        assert.ok(commands.some(command => command.find === 'rows' && command.readConcern?.level === 'majority'));
        const continuations = commands.filter(command => command.getMore);
        assert.ok(continuations.length >= 6);
        assert.ok(continuations.every(command => !Object.hasOwn(command, 'readConcern')));
        assert.equal(await db.collection('rows').countDocuments({}), 4);
        observed.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node collection read concerns, session cursors, inherited options and standalone errors passed');
