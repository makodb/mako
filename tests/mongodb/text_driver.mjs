// Native text indexes, ranked reads, old scores on new images, and key maintenance.
import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const uri of JSON.parse(process.argv[2])) {
    const options = {directConnection: true, retryWrites: false};
    const client = new MongoClient(`mongodb://${uri}`, options);
    const strict = new MongoClient(`mongodb://${uri}`, {
        ...options, serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('driver_text_probe');
    try {
        const books = db.collection('books');
        const search = ($search, opts = {}) => ({$text: {$search, ...opts}});
        const filter = {tenant: 3, ...search('blue')};
        const score = {$meta: 'textScore'};
        const sort = {rank: score, _id: 1};
        const projection = {_id: 1, rank: score};
        await books.insertMany([
            {_id: 1, tenant: 3, title: 'Blue blue', body: 'sky'},
            {_id: 2, tenant: 3, title: 'café', body: 'Blue lakes'},
            {_id: 3, tenant: 3, title: 'blue', body: 'blue sky'},
            {_id: 4, tenant: 1, title: 'blue'},
        ]);
        await assert.rejects(books.findOne(filter), error => error.code === 27);
        const name = await books.createIndex({tenant: 1, title: 'text', body: 'text'},
            {name: 'tenant_search', weights: {title: 2}});
        const spec = (await books.listIndexes().toArray()).find(index => index.name === name);
        assert.deepEqual(spec.key, {tenant: 1, _fts: 'text', _ftsx: 1});
        assert.equal(spec.textIndexVersion, 3);
        assert.deepEqual(spec.weights, {body: 1, title: 2});
        const expected = [{_id: 1, rank: 3}, {_id: 3, rank: 2.95}, {_id: 2, rank: 0.75}];
        const plan = await books.find(filter, {projection, sort}).explain('executionStats');
        assert.equal(plan.executionStats.nReturned, 3);
        assert.equal(plan.executionStats.totalKeysExamined, 3);
        const text = plan.queryPlanner.winningPlan.inputStage.inputStage;
        assert.equal(text.stage, 'TEXT_MATCH');
        assert.deepEqual(text.indexPrefix, {tenant: 3});
        assert.equal(text.inputStage.stage, 'TEXT_OR');
        assert.deepEqual(await books.find(filter, {projection, sort, batchSize: 1}).toArray(), expected);
        const stages = [{$match: filter}, {$sort: sort}, {$project: projection}];
        assert.deepEqual(await books.aggregate(stages, {batchSize: 1}).toArray(), expected);
        assert.equal(await books.countDocuments({tenant: 3, ...search('blue -sky')}), 1);
        assert.equal(await books.countDocuments({tenant: 3, ...search('cafe', {$diacriticSensitive: true})}), 0);
        assert.equal(await books.countDocuments({tenant: 3, ...search('CAFE')}), 1);
        assert.equal(await books.countDocuments({tenant: 3, ...search('"blue sky"')}), 1);
        await assert.rejects(books.findOne(search('blue')), error => error.code === 291);
        await assert.rejects(books.findOne(filter, {hint: name}), error => error.code === 2);
        await assert.rejects(strict.db(db.databaseName).collection('books').findOne(filter),
            error => error.code === 291);
        const updated = await books.findOneAndUpdate(filter, {$set: {title: 'sunset'}},
            {sort, projection, returnDocument: 'after'});
        assert.deepEqual(updated, expected[0]);
        assert.deepEqual(await books.distinct('_id', filter), [2, 3]);
        assert.equal((await books.updateMany(filter, {$set: {title: 'blue ocean'}})).modifiedCount, 2);
        assert.equal((await books.deleteMany(filter)).deletedCount, 2);
        assert.equal(await books.countDocuments({...filter, tenant: 1}), 1);
        await books.dropIndex(name);
        await assert.rejects(books.findOne(filter), error => error.code === 27);
    } finally {
        await db.dropDatabase();
        await strict.close();
        await client.close();
    }
}
