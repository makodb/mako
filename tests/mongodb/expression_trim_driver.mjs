import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_trim_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: '\0 \t aé😀x \u200a'}, {_id: 1, v: '  abc  '},
            {_id: 2, v: null}, {_id: 3, v: '\u2028x\u2028'}]);
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            both: {$trim: {input: '$v'}}, left: {$ltrim: {input: '$v'}}, right: {$rtrim: {input: '$v'}},
            custom: {$trim: {input: {$trim: {input: '$v'}}, chars: 'aé😀'}},
        }}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, both: 'aé😀x', left: 'aé😀x \u200a', right: '\0 \t aé😀x', custom: 'x'},
            {_id: 1, both: 'abc', left: 'abc  ', right: '  abc', custom: 'bc'},
            {_id: 2, both: null, left: null, right: null, custom: null},
            {_id: 3, both: '\u2028x\u2028', left: '\u2028x\u2028', right: '\u2028x\u2028', custom: '\u2028x\u2028'},
        ]);
        const cursors = [' ', ' a'].map(chars => rows.find({_id: {$in: [1, 2]}}, {
            let: {chars}, projection: {_id: 1, r: {$trim: {input: '$v', chars: '$$chars'}}},
            sort: {_id: 1}, batchSize: 1,
        }));
        const interleaved = [];
        for (let index = 0; index < 2; index++) {
            for (let cursor = 0; cursor < 2; cursor++) {
                const row = await cursors[cursor].next();
                assert.deepEqual(row, {_id: index+1, r: index === 1 ? null : ['abc', 'bc'][cursor]});
                interleaved.push(row);
            }
        }
        await Promise.all(cursors.map(cursor => cursor.close()));
        await rows.updateMany({}, [{$set: {normalized: {$trim: {input: '$v'}}}}]);
        assert.equal((await rows.findOne({_id: 0})).normalized, 'aé😀x');
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {changed: true}},
            {$set: {r: {$trim: {input: '$v', chars: 'x'.repeat(4097)}}}}]), error => error.code === 12066800);
        assert.equal((await rows.findOne({_id: 0})).changed, undefined);
        const limits = await rows.aggregate([{$match: {_id: 0}}, {$project: {
            exact: {$trim: {input: 'éxé', chars: 'é'.repeat(2048)}},
            separate: {$trim: {input: 'e\u0301xe\u0301', chars: 'e'}},
        }}]).toArray();
        assert.deepEqual(limits, [{_id: 0, exact: 'x', separate: '\u0301xe\u0301'}]);
        await assert.rejects(rows.aggregate([{$project: {r: {$trim: {input: '$v', chars: 'é'.repeat(2049)}}}}]).toArray(),
            error => error.code === 12066800);
        observations.push([actual, interleaved, limits]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node trim whitespace, byte limits, atomic updates and cursor variables passed');
