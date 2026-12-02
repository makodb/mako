import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const replace = (input, find, replacement) => ({$replaceAll: {input, find, replacement}});
function stringDocument(bytes) {
    const header = Buffer.alloc(11);
    header.writeInt32LE(bytes.length + 13);
    header[4] = 2;
    header[5] = 'r'.charCodeAt(0);
    header.writeInt32LE(bytes.length + 1, 7);
    return Buffer.concat([header, bytes, Buffer.from([0, 0])]);
}

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_replace_all_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 'aé😀\0aé😀'}, {_id: 1, v: 'abcabc'},
            {_id: 2, v: null}, {_id: 3, v: 'e\u0301é'}]);
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            all: replace('$v', 'a', 'X'), unicode: replace('$v', 'é', 'E'),
        }}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, all: 'Xé😀\0Xé😀', unicode: 'aE😀\0aE😀'},
            {_id: 1, all: 'XbcXbc', unicode: 'abcabc'},
            {_id: 2, all: null, unicode: null},
            {_id: 3, all: 'e\u0301é', unicode: 'e\u0301E'},
        ]);

        // Request raw cursor rows so BSON bytes, including invalid UTF-8, are
        // checked before the driver's normal string decoder sees them.
        const raw = await rows.find({_id: 0}, {raw: true,
            projection: {_id: 0, r: replace('$v', '', 'X')}, batchSize: 1}).toArray();
        const inserted = Buffer.concat([...Buffer.from('aé😀\0aé😀')]
            .flatMap(byte => [Buffer.from('X'), Buffer.from([byte])]).concat(Buffer.from('X')));
        assert.deepEqual(raw, [stringDocument(inserted)]);

        const cursors = ['X', 'Y'].map(replacement => rows.find({_id: {$in: [1, 2]}}, {
            let: {replacement}, projection: {_id: 1, r: replace('$v', 'a', '$$replacement')},
            sort: {_id: 1}, batchSize: 1,
        }));
        const interleaved = [];
        for (let index = 0; index < 2; index++) {
            for (let cursor = 0; cursor < 2; cursor++) {
                const row = await cursors[cursor].next();
                assert.deepEqual(row, {_id: index+1, r: index === 1 ? null : ['XbcXbc', 'YbcYbc'][cursor]});
                interleaved.push(row);
            }
        }
        await Promise.all(cursors.map(cursor => cursor.close()));
        await rows.updateMany({}, [{$set: {changed: replace('$v', 'a', 'X')}}]);
        assert.equal((await rows.findOne({_id: 0})).changed, 'Xé😀\0Xé😀');
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {partial: true}},
            {$set: {r: replace('$v', 'a', 1)}}]), error => error.code === 51744);
        assert.equal((await rows.findOne({_id: 0})).partial, undefined);
        await assert.rejects(rows.aggregate([{$project: {r: replace(null, 1, 'X')}}]).toArray(),
            error => error.code === 51745);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: replace('$v', 1, 'X')}}}]).toArray(),
            error => error.code === 51745);
        const skipped = await rows.aggregate([{$match: {_id: 1}}, {$project: {
            r: {$cond: [true, 7, replace(null, 1, 1)]}, overlap: replace('aaaaa', 'aa', 'X'),
        }}]).toArray();
        assert.deepEqual(skipped, [{_id: 1, r: 7, overlap: 'XXa'}]);
        observations.push([actual, raw, interleaved, skipped]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node all string replacement, raw BSON, deferred errors and cursor variables passed');
