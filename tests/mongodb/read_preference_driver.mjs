import assert from 'node:assert/strict';
import {MongoClient, ReadPreference} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}/?directConnection=true`, {monitorCommands: true});
    const commands = [];
    client.on('commandStarted', event => commands.push(event.command));
    const db = client.db('node_read_preference');
    try {
        await db.dropDatabase();
        await db.collection('rows').insertMany([0, 1, 2, 3].map(_id => ({_id, n: _id})));
        const results = [];
        for (const mode of ['primary', 'primaryPreferred', 'secondary', 'secondaryPreferred', 'nearest']) {
            const preference = mode === 'primary' ? new ReadPreference(mode) :
                new ReadPreference(mode, [{dc: 'west'}], {maxStalenessSeconds: 90, hedge: {enabled: false}});
            const rows = db.collection('rows', {readPreference: preference});
            const session = client.startSession({causalConsistency: false});
            try {
                const found = await rows.find({}, {hint: '_id_', batchSize: 1, session}).toArray();
                const aggregate = await rows.aggregate([], {hint: '_id_', batchSize: 1, session}).toArray();
                assert.deepEqual(found.map(row => row._id), [0, 1, 2, 3]);
                assert.deepEqual(aggregate, found);
                assert.equal(await rows.estimatedDocumentCount(), 4);
                assert.equal(await rows.countDocuments({}), 4);
                assert.deepEqual(await rows.distinct('n'), [0, 1, 2, 3]);
                results.push(found);
            } finally {
                await session.endSession();
            }
        }
        assert.ok(commands.filter(command => command.getMore).length >= 10);
        const routes = commands.filter(command => command.find || command.aggregate || command.getMore)
            .map(command => ({kind: command.find ? 'find' : command.aggregate ? 'aggregate' : 'getMore',
                              preference: command.$readPreference ?? null}));
        observed.push({results, routes});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node read preference modes, tags, hedging, staleness and session cursors passed');
