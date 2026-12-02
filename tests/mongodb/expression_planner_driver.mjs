import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

function options(depth) {
    const letValues = {v0: 0};
    for (let i = 1; i <= depth; i++) letValues[`v${i}`] = {a: `$$v${i - 1}`};
    const expression = {$isArray: {$sortArray: {input: [`$$v${depth}`, '$_id'], sortBy: 1}}};
    return [letValues, expression];
}

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_planner_node');
    try {
        await db.collection('rows').insertOne({_id: 0});
        await db.createCollection('empty');
        for (const name of ['rows', 'empty', 'missing']) {
            const rows = db.collection(name);
            let [letValues, expression] = options(194);
            await assert.rejects(rows.aggregate([{$project: {r: expression}}], {let: letValues}).toArray(),
                                 error => error.code === 15);
            assert.deepEqual(await rows.find({}, {projection: {r: expression}, let: letValues}).toArray(),
                             name === 'rows' ? [{_id: 0, r: true}] : []);
            [letValues, expression] = options(195);
            const find = () => rows.find({}, {projection: {r: expression}, let: letValues}).toArray();
            if (name === 'missing') assert.deepEqual(await find(), []);
            else await assert.rejects(find(), error => error.code === 15);
            await assert.rejects(rows.aggregate([{$match: {$expr: expression}}], {let: letValues}).toArray(),
                                 error => error.code === 15);
            [letValues, expression] = options(200);
            assert.deepEqual(await rows.find({_id: 0}, {projection: {r: expression}, let: letValues}).toArray(),
                             name === 'rows' ? [{_id: 0, r: true}] : []);
            const group = {$group: {_id: null, r: {$first: expression}}};
            if (name === 'missing') assert.deepEqual(await rows.aggregate([group], {let: letValues}).toArray(), []);
            else await assert.rejects(rows.aggregate([group], {let: letValues}).toArray(), error => error.code === 15);
            assert.deepEqual(await rows.aggregate([{$set: {unused: 1}}, group], {let: letValues}).toArray(),
                             name === 'rows' ? [{_id: null, r: true}] : []);
            const deferred = {$isArray: {$getField: {field: 'a', input: '$$v200'}}};
            assert.deepEqual(await rows.aggregate([{$project: {r: deferred}}], {let: letValues}).toArray(),
                             name === 'rows' ? [{_id: 0, r: false}] : []);
        }
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node planner nesting, variable folding and collection boundaries passed');
