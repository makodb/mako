import assert from 'node:assert/strict';
import {MongoClient, MongoBulkWriteError} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, monitorCommands: true,
    });
    const commands = [];
    client.on('commandStarted', event => commands.push(event.commandName));
    await client.connect();
    const db = client.db('statement_write_driver');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, n: 3}, {_id: 2, n: 1}, {_id: 3, n: 2}]);
        await rows.createIndex({n: 1}, {name: 'n_idx'});
        const results = [];
        results.push(await rows.updateOne({}, {$inc: {hits: 1}}, {sort: {n: -1}, hint: 'n_idx'}));
        assert.equal((await rows.findOne({_id: 1})).hits, 1);
        const moving = await rows.updateMany({n: {$gte: 1}}, {$inc: {n: 1}}, {hint: 'n_idx'});
        assert.equal(moving.matchedCount, 3);
        assert.equal(moving.modifiedCount, 3);
        results.push(moving);
        const first = await rows.deleteOne({n: {$gte: 2}}, {hint: 'n_idx'});
        assert.equal(first.deletedCount, 1);
        assert.equal(await rows.findOne({_id: 2}), null);
        results.push(first);
        const bound = await rows.deleteMany({$expr: {$lt: ['$n', '$$ceiling']}}, {
            let: {ceiling: 4}, hint: 'n_idx',
        });
        assert.equal(bound.deletedCount, 1);
        results.push(bound, await rows.find().toArray());
        results.push(await rows.replaceOne({_id: 1}, {n: 8}, {hint: '_id_'}));
        let failure;
        try {
            await rows.bulkWrite([
                {updateOne: {filter: {}, update: {$inc: {n: 1}}, hint: 'absent'}},
                {updateMany: {filter: {}, update: {$inc: {n: 1}}, hint: 'n_idx'}},
                {deleteMany: {filter: {n: {$lt: 0}}, hint: 'n_idx'}},
            ], {ordered: false});
        } catch (error) { failure = error; }
        assert.ok(failure instanceof MongoBulkWriteError);
        assert.equal(failure.writeErrors[0].code, 2);
        assert.equal(failure.result.modifiedCount, 1);
        results.push(failure.result.modifiedCount, failure.writeErrors[0].errmsg);
        const upsert = await rows.updateOne({_id: 9}, [{$set: {n: '$$value'}}], {
            let: {value: 7}, hint: '_id_', upsert: true,
        });
        assert.equal(upsert.upsertedId, 9);
        results.push(upsert);
        const strict = await db.command({delete: 'rows', let: {ceiling: 8},
            deletes: [{q: {$expr: {$lt: ['$n', '$$ceiling']}}, limit: 0, hint: 'n_idx'}],
            apiVersion: '1', apiStrict: true});
        assert.equal(strict.n, 1);
        results.push(await rows.find().sort({_id: 1}).toArray());
        assert.ok(commands.includes('update') && commands.includes('delete'));
        observed.push(results);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node standalone write hints, sorted updates, moving keys, variables and partial failures passed');
