import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const local = (vars, body) => ({$let: {vars, in: body}});
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_let_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, n: 1, v: {a: 3}}, {_id: 1, n: 2, v: null}, {_id: 2, n: 3, v: {a: 5}}]);
        const expression = local({x: '$n'}, ['$$x', local({x: {$add: ['$$x', 1]}}, '$$x'), '$$x']);
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [{_id: 0, r: [1, 2, 1]}, {_id: 1, r: [2, 3, 2]}, {_id: 2, r: [3, 4, 3]}]);
        const rebound = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: local({CURRENT: '$v'}, ['$a', '$$ROOT.n'])}}]).toArray();
        assert.deepEqual(rebound, [{_id: 0, r: [3, 1]}, {_id: 1, r: [null, 2]}, {_id: 2, r: [5, 3]}]);
        const unused = local({x: {$divide: ['$n', 0]}}, 1);
        const grouped = await rows.aggregate([{$group: {_id: null, r: {$first: unused}}}]).toArray();
        assert.deepEqual(grouped, [{_id: null, r: 1}]);
        await assert.rejects(rows.aggregate([{$project: {r: unused}}]).toArray(), error => error.code === 2);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: unused}, tag: {$first: {$type: '$n'}}}}]).toArray(), error => error.code === 2);
        const cursors = [10, 20].map(owner => rows.find({}, {
            let: {owner}, projection: {_id: 1, r: local({x: {$add: ['$n', '$$owner']}}, ['$$x', '$$owner'])}, batchSize: 1,
        }).sort({_id: 1}));
        const interleaved = [];
        for (let row = 0; row < 3; row++) {
            for (let owner = 0; owner < cursors.length; owner++) interleaved.push(await cursors[owner].next());
        }
        assert.deepEqual(interleaved, [
            {_id: 0, r: [11, 10]}, {_id: 0, r: [21, 20]}, {_id: 1, r: [12, 10]},
            {_id: 1, r: [22, 20]}, {_id: 2, r: [13, 10]}, {_id: 2, r: [23, 20]},
        ]);
        await Promise.all(cursors.map(cursor => cursor.close()));
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 3);
        const stored = await rows.find({}, {projection: {_id: 1, r: 1}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        await assert.rejects(rows.aggregate([{$project: {r: local({x: 1, y: '$$x'}, '$$y')}}]).toArray(), error => error.code === 17276);
        await assert.rejects(rows.aggregate([{$project: {r: local({INVALID: 1}, 1)}}]).toArray(), error => error.code === 9);
        observations.push([projected, rebound, grouped, interleaved, stored]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node lexical variables, shadowing, binding elimination and interleaved cursors passed');
