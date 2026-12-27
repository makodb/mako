import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const sum = {$reduce: {input: '$v', initialValue: 0, in: {$add: ['$$value', '$$this']}}};
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    const plain = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await Promise.all([client.connect(), plain.connect()]);
    const db = client.db('expression_iteration_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: [1, 2, 3]}, {_id: 1, v: []}, {_id: 2, v: null}]);
        const projection = {
            mapped: {$map: {input: '$v', as: 'x', in: {$add: ['$$x', 10]}}},
            filtered: {$filter: {input: '$v', cond: {$gt: ['$$this', 1]}}},
            reduced: sum,
        };
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: projection}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, mapped: [11, 12, 13], filtered: [2, 3], reduced: 6},
            {_id: 1, mapped: [], filtered: [], reduced: 0},
            {_id: 2, mapped: null, filtered: null, reduced: null},
        ]);
        const matching = await rows.find({$expr: {$gte: [sum, 3]}}, {projection: {_id: 1}}).toArray();
        assert.deepEqual(matching, [{_id: 0}]);
        const rebound = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            r: {$map: {input: [{a: 5}, {a: 6}], as: 'CURRENT', in: ['$a', '$$ROOT._id']}},
        }}]).toArray();
        assert.deepEqual(rebound, [{_id: 0, r: [[5, 0], [6, 0]]}, {_id: 1, r: [[5, 1], [6, 1]]}, {_id: 2, r: [[5, 2], [6, 2]]}]);
        const limited = {$filter: {input: '$v', as: 'x', cond: {$gt: ['$$x', 1]}, limit: 1}};
        await assert.rejects(rows.aggregate([{$project: {r: limited}}]).toArray(), error => error.code === 323);
        await assert.rejects(rows.aggregate([{$project: {r: {$cond: [true, 1, limited]}}}]).toArray(), error => error.code === 323);
        const accepted = await plain.db(db.databaseName).collection('rows').aggregate([
            {$sort: {_id: 1}}, {$project: {r: limited}},
        ]).toArray();
        assert.deepEqual(accepted, [{_id: 0, r: [2]}, {_id: 1, r: []}, {_id: 2, r: null}]);
        const cursors = [10, 20].map(owner => rows.find({}, {
            let: {owner}, projection: {_id: 1, r: {$map: {input: '$v', as: 'x', in: {$add: ['$$x', '$$owner']}}}}, batchSize: 1,
        }).sort({_id: 1}));
        const interleaved = [];
        for (let row = 0; row < 3; row++) for (const cursor of cursors) interleaved.push(await cursor.next());
        assert.deepEqual(interleaved, [
            {_id: 0, r: [11, 12, 13]}, {_id: 0, r: [21, 22, 23]}, {_id: 1, r: []},
            {_id: 1, r: []}, {_id: 2, r: null}, {_id: 2, r: null},
        ]);
        await Promise.all(cursors.map(cursor => cursor.close()));
        assert.equal((await rows.updateMany({}, [{$set: {r: sum}}])).modifiedCount, 3);
        const stored = await rows.find({}, {projection: {_id: 1, r: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, [{_id: 0, r: 6}, {_id: 1, r: 0}, {_id: 2, r: null}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$map: {input: '$v', as: 'INVALID', in: 1}}}}]).toArray(), error => error.code === 9);
        observations.push([actual, matching, rebound, accepted, interleaved, stored]);
    } finally {
        await db.dropDatabase();
        await Promise.all([client.close(), plain.close()]);
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node mapping, filtering, reduction, strict API limits and scoped cursors passed');
