import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, MongoClientBulkWriteError} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('collection_validator_node');
    try {
        await db.dropDatabase();
        const validator = {key: {$gte: 0}};
        const rows = await db.createCollection('rows', {validator});
        await rows.createIndex({key: 1}, {name: 'key_index'});
        await rows.insertOne({_id: 1, key: 1});
        let rejected;
        await assert.rejects(rows.insertOne({_id: 2, key: -1}), error => {
            assert.equal(error.code, 121);
            rejected = error.errorResponse.errInfo;
            assert.deepEqual(rejected, {failingDocumentId: 2, details: {
                operatorName: '$gte', specifiedAs: validator,
                reason: 'comparison failed', consideredValue: -1,
            }});
            return true;
        });
        await rows.insertOne({_id: 2, key: -1}, {bypassDocumentValidation: true});
        assert.equal((await rows.updateOne({_id: 2}, {$set: {key: -1}})).modifiedCount, 0);
        await assert.rejects(rows.updateOne({_id: 1}, {$set: {key: -2}}), error => error.code === 121);
        assert.deepEqual(await rows.find({key: 1}).hint('key_index').toArray(), [{_id: 1, key: 1}]);
        await db.command({collMod: 'rows', validationLevel: 'moderate'});
        assert.equal((await rows.updateOne({_id: 2}, {$set: {key: -2}})).modifiedCount, 1);
        await assert.rejects(rows.insertOne({_id: 3, key: -1}), error => error.code === 121);
        await assert.rejects(rows.findOneAndUpdate({_id: 1}, {$set: {key: -3}}), error => error.code === 121);
        assert.equal((await rows.findOneAndUpdate({_id: 1}, {$set: {key: -3}}, {
            bypassDocumentValidation: true, returnDocument: 'after',
        })).key, -3);
        await db.command({collMod: 'rows', validationLevel: 'strict'});
        let bulkFailure;
        try {
            await client.bulkWrite([
                {namespace: `${db.databaseName}.rows`, name: 'insertOne', document: {_id: 3, key: -1}},
                {namespace: `${db.databaseName}.rows`, name: 'insertOne', document: {_id: 4, key: 4}},
            ], {ordered: false, verboseResults: true});
        } catch (error) { bulkFailure = error; }
        assert.ok(bulkFailure instanceof MongoClientBulkWriteError);
        assert.equal(bulkFailure.writeErrors.get(0).code, 121);
        assert.equal(bulkFailure.partialResult.insertedCount, 1);
        const bypassed = await client.bulkWrite([
            {namespace: `${db.databaseName}.rows`, name: 'insertOne', document: {_id: 3, key: -1}},
            {namespace: `${db.databaseName}.rows`, name: 'updateOne', filter: {_id: 4}, update: {$set: {key: -4}}},
        ], {bypassDocumentValidation: true});
        assert.equal(bypassed.insertedCount, 1);
        assert.equal(bypassed.modifiedCount, 1);
        await db.command({collMod: 'rows', validationAction: 'warn'});
        await rows.insertOne({_id: 5, key: -5});
        await db.command({collMod: 'rows', validator: {$jsonSchema: {
            required: ['key'], properties: {key: {bsonType: 'int'}},
        }}, validationAction: 'error'});
        await assert.rejects(rows.insertOne({_id: 6, key: 'wrong'}), error => error.code === 121);
        await rows.insertOne({_id: 6, key: 6});
        const options = (await db.listCollections({name: 'rows'}).toArray())[0].options;
        assert.equal(options.validationLevel, 'strict');
        assert.equal(options.validationAction, 'error');
        observed.push({rejected, options, rows: await rows.find().sort({_id: 1}).toArray()});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node collection validation, write bypass, indexes, bulk errors and schema diagnostics passed');
