import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, Decimal128, Timestamp} from 'mongodb';
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_string_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 'AbC:Dé'}, {_id: 1, v: ''}, {_id: 2, v: null}]);
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            lower: {$toLower: '$v'}, upper: {$toUpper: '$v'}, parts: {$split: ['$v', ':']},
            joined: {$concat: ['(', '$v', ')']}, compared: {$strcasecmp: ['$v', 'ABC:DÉ']},
        }}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, lower: 'abc:dé', upper: 'ABC:Dé', parts: ['AbC', 'Dé'], joined: '(AbC:Dé)', compared: 1},
            {_id: 1, lower: '', upper: '', parts: [''], joined: '()', compared: -1},
            {_id: 2, lower: '', upper: '', parts: null, joined: null, compared: -1},
        ]);
        const cursors = ['a', 'b'].map(prefix => rows.find({}, {
            let: {prefix}, projection: {_id: 1, r: {$concat: ['$$prefix', {$toUpper: '$v'}]}},
            sort: {_id: 1}, batchSize: 1,
        }));
        const interleaved = [];
        for (let index = 0; index < 3; index++) {
            for (let cursor = 0; cursor < 2; cursor++) {
                const row = await cursors[cursor].next();
                assert.deepEqual(row, {_id: index, r: ['a', 'b'][cursor] + (index === 0 ? 'ABC:Dé' : '')});
                interleaved.push(row);
            }
        }
        await Promise.all(cursors.map(cursor => cursor.close()));
        await rows.updateMany({}, [{$set: {normalized: {$toLower: '$v'}}}]);
        assert.equal((await rows.findOne({_id: 0})).normalized, 'abc:dé');
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {v: 'changed'}}, {$set: {r: {$split: ['$v', '']}}}]), error => error.code === 40087);
        assert.equal((await rows.findOne({_id: 0})).v, 'AbC:Dé');
        const formats = await rows.aggregate([{$match: {_id: 0}}, {$project: {
            decimal: {$toLower: {$literal: Decimal128.fromString('1.2300')}},
            timestamp: {$toUpper: {$literal: new Timestamp({t: 1, i: 2})}},
            nul: {$toUpper: 'a\x00b'},
        }}]).toArray();
        assert.deepEqual(formats, [{_id: 0, decimal: '1.2300', timestamp: 'JAN  1 00:00:01:2', nul: 'A\x00B'}]);
        observations.push([actual, interleaved, formats]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node string expressions, BSON formats, writes and cursor bindings passed');
