import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const measured = input => ({$isArray: {$sortArray: {input: [input], sortBy: 1}}});
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_planner_bytes_node');
    try {
        await db.collection('rows').insertOne({_id: 0});
        await db.createCollection('empty');
        for (const [chunks, code] of [[17, 10334], [126, 13548]]) {
            const letValues = {chunk: 'x'.repeat(1024 * 1024), big: Array(chunks).fill('$$chunk')};
            const expression = measured('$$big');
            for (const name of ['rows', 'empty', 'missing']) {
                const rows = db.collection(name);
                await assert.rejects(rows.aggregate([{$project: {r: expression}}], {let: letValues}).toArray(),
                                     error => error.code === code);
                const find = () => rows.find({}, {projection: {r: expression}, let: letValues}).toArray();
                if (name === 'missing') assert.deepEqual(await find(), []);
                else await assert.rejects(find(), error => error.code === code);
                const group = {$group: {_id: null, r: {$first: expression}}};
                if (name === 'missing') {
                    assert.deepEqual(await rows.aggregate([group], {let: letValues}).toArray(), []);
                } else {
                    await assert.rejects(rows.aggregate([group], {let: letValues}).toArray(),
                                         error => error.code === code);
                }
                assert.deepEqual(await rows.aggregate([{$set: {unused: 1}}, group], {let: letValues}).toArray(),
                                 name === 'rows' ? [{_id: null, r: true}] : []);
                assert.deepEqual(await rows.find({_id: 0}, {projection: {r: expression}, let: letValues}).toArray(),
                                 name === 'rows' ? [{_id: 0, r: true}] : []);
            }
        }
        const letValues = {chunk: 'x'.repeat(1024 * 1024), big: Array(9).fill('$$chunk')};
        const projection = {a: measured('$$big'), b: measured('$$big')};
        await assert.rejects(db.collection('rows').aggregate([{$project: projection}], {let: letValues}).toArray(),
                             error => error.code === 10334);
        assert.deepEqual(await db.collection('rows').find({}, {projection, let: letValues}).toArray(),
                         [{_id: 0, a: true, b: true}]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node planner BSON size, buffer limits and independent expression cloning passed');
