import assert from 'node:assert/strict';
import {BSONRegExp, MongoClient, ServerApiVersion} from 'mongodb';

const expression = (op, input, regex, options) => ({[op]: {
    input, regex, ...(options === undefined ? {} : {options}),
}});
const match = (text, idx, captures = []) => ({match: text, idx, captures});
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_regex_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 'aé😀Abca'}, {_id: 1, v: 'bbb'},
            {_id: 2, v: null}, {_id: 3, v: 'e\u0301é'}]);
        const all = expression('$regexFindAll', '$v', '(a)(b)?', 'i');
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            first: expression('$regexFind', '$v', new BSONRegExp('(a)(b)?', 'i')),
            all, matches: expression('$regexMatch', '$v', '(a)(b)?', 'i'),
        }}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, first: match('a', 0, ['a', null]),
                all: [match('a', 0, ['a', null]), match('Ab', 3, ['A', 'b']), match('a', 6, ['a', null])], matches: true},
            ...[1, 2, 3].map(_id => ({_id, first: null, all: [], matches: false})),
        ]);
        const unicode = await rows.findOne({_id: 3}, {projection: {_id: 0,
            r: expression('$regexFindAll', '$v', '(é)|(e\u0301)')}});
        assert.deepEqual(unicode, {r: [match('e\u0301', 0, [null, 'e\u0301']), match('é', 2, ['é', null])]});
        const empty = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0,
            r: expression('$regexFindAll', 'é😀', ''),
            blank: expression('$regexFindAll', '', ''),
        }}]).toArray();
        assert.deepEqual(empty, [{r: [match('', 0), match('', 1)], blank: [match('', 0)]}]);

        const cursors = ['', 'i'].map(flags => rows.find({_id: {$in: [0, 1]}}, {
            let: {flags}, projection: {_id: 1, r: expression('$regexMatch', '$v', '^A', '$$flags')},
            sort: {_id: 1}, batchSize: 1,
        }));
        const interleaved = [];
        for (let index = 0; index < 2; index++) {
            for (let cursor = 0; cursor < 2; cursor++) {
                const row = await cursors[cursor].next();
                assert.deepEqual(row, {_id: index, r: index === 0 && cursor === 1});
                interleaved.push(row);
            }
        }
        await Promise.all(cursors.map(cursor => cursor.close()));
        await rows.updateMany({}, [{$set: {results: all}}]);
        assert.deepEqual((await rows.findOne({_id: 0})).results, actual[0].all);
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {partial: true}},
            {$set: {r: expression('$regexFind', '$v', 1)}}]), error => error.code === 51105);
        assert.equal((await rows.findOne({_id: 0})).partial, undefined);
        await rows.insertOne({_id: 4, v: 17});
        await assert.rejects(rows.aggregate([{$match: {_id: 4}}, {$project: {
            r: expression('$regexMatch', '$v', 'a'),
        }}]).toArray(), error => error.code === 51104);
        await assert.rejects(rows.aggregate([{$match: {_id: 4}}, {$group: {
            _id: null, r: {$first: expression('$regexFind', '$v', 'a')},
        }}]).toArray(), error => error.code === 51104);
        await db.collection('bad').insertOne({_id: 0, v: 17});
        await assert.rejects(db.collection('bad').aggregate([{$group: {
            _id: null, r: {$first: expression('$regexFind', '$v', 'a')},
        }}]).toArray(), error => error.code === 5073401);
        observations.push([actual, unicode, empty, interleaved]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node regex captures, code point indexes, writes and cursor variables passed');
