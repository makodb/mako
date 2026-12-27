import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';
const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: false},
    });
    await client.connect();
    const db = client.db('schema_keyword_node');
    try {
        await db.dropDatabase();
        const schema = {
            bsonType: 'object', required: ['name', 'score', 'tags'],
            properties: {
                _id: {bsonType: 'int'},
                name: {type: 'string', pattern: '^[a-z]+$', minLength: 2, maxLength: 8},
                score: {bsonType: 'int', minimum: 0, maximum: 10, multipleOf: 2},
                tags: {type: 'array', minItems: 1, maxItems: 3, uniqueItems: true,
                    items: {enum: ['red', 'blue', 'green']}},
            },
            additionalProperties: false,
        };
        const rows = await db.createCollection('rows', {validator: {$jsonSchema: schema}});
        const valid = {_id: 1, name: 'alpha', score: 4, tags: ['red', 'blue']};
        await rows.insertOne(valid);
        const rejected = [];
        for (const document of [
            {...valid, _id: 2, score: 3},
            {...valid, _id: 2, tags: ['red', 'red']},
            {...valid, _id: 2, name: 'UPPER'},
            {...valid, _id: 2, extra: true},
        ]) {
            await assert.rejects(rows.insertOne(document), error => {
                assert.equal(error.code, 121);
                rejected.push(error.errorResponse.errInfo);
                return true;
            });
        }
        await rows.insertOne({...valid, _id: 2, score: 3}, {bypassDocumentValidation: true});
        const filter = {$jsonSchema: schema};
        assert.deepEqual(await rows.find(filter).sort({_id: 1}).toArray(), [valid]);
        assert.equal(await rows.countDocuments(filter), 1);
        assert.deepEqual(await rows.distinct('_id', filter), [1]);
        assert.deepEqual(await rows.aggregate([{$project: {name: 1, score: 1}}, {$match: filter}]).toArray(), []);
        const invalid = await rows.find({$nor: [filter]}).toArray();
        assert.equal(invalid.length, 1);
        assert.equal(invalid[0]._id, 2);
        await db.command({collMod: 'rows', validationLevel: 'off'});
        assert.equal((await rows.updateMany(filter, {$set: {matched: true}})).modifiedCount, 1);
        const options = (await db.listCollections({name: 'rows'}).toArray())[0].options;
        observed.push({rejected, options, rows: await rows.find().sort({_id: 1}).toArray()});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node JSON Schema constraints, filter contexts, write selection and validation details passed');
