import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_zip_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, a: [1, 2], b: [3]}, {_id: 1, a: [], b: [4]}, {_id: 2, a: null, b: []}]);
        const zipped = {$zip: {inputs: ['$a', '$b'], useLongestLength: true, defaults: ['$$REMOVE', '$$REMOVE']}};
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: zipped,
            types: {$map: {input: zipped, in: {$map: {input: '$$this', in: {$type: '$$this'}}}}},
        }}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, r: [[1, 3], [2]], types: [['int', 'int'], ['int', 'missing']]},
            {_id: 1, r: [[4]], types: [['missing', 'int']]},
            {_id: 2, r: null, types: null},
        ]);
        const expressionRows = await rows.aggregate([{$match: {_id: 0}}, {$project: {v: {$arrayElemAt: [zipped, 1]}}},
            {$match: {$expr: {$eq: [{$size: '$v'}, 1]}}}, {$project: {n: {$size: '$v'}}},
        ]).toArray();
        assert.deepEqual(expressionRows, [{_id: 0, n: 2}]);
        const cursors = [100, 200].map(owner => rows.find({_id: 0}, {
            let: {owner}, projection: {_id: 1, r: {$zip: {inputs: ['$a', ['$$owner']], useLongestLength: true, defaults: [0, '$$owner']}}}, batchSize: 1,
        }));
        const interleaved = [await cursors[0].next(), await cursors[1].next()];
        assert.deepEqual(interleaved, [{_id: 0, r: [[1, 100], [2, 100]]}, {_id: 0, r: [[1, 200], [2, 200]]}]);
        await Promise.all(cursors.map(c => c.close()));
        await rows.updateOne({_id: 0}, [{$set: {r: {$arrayElemAt: [zipped, 1]}, n: {$size: {$arrayElemAt: [zipped, 1]}}}}]);
        const stored = await rows.findOne({_id: 0}, {projection: {_id: 1, r: 1, n: 1}});
        assert.deepEqual(stored, {_id: 0, r: [2], n: 2});
        await assert.rejects(rows.aggregate([{$project: {r: {$zip: {inputs: []}}}}]).toArray(), error => error.code === 34465);
        observations.push([actual, expressionRows, interleaved, stored]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node zip arrays, missing slots, query views, writes and cursor bindings passed');
