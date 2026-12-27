import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const uri = `mongodb://${process.argv[2]}`;
const database = 'authz_test';
const denied = error => error.code === 13;
const connect = username => new MongoClient(uri, {
    directConnection: true, retryWrites: false, maxPoolSize: 1,
    ...(username ? {
        auth: {username, password: 'example-only'},
        authSource: database,
    } : {}),
});

const anonymous = connect();
const reader = connect('reader');
const writer = connect('writer');
const narrow = connect('narrow');
try {
    const db = reader.db(database);
    const collection = db.collection('visible');
    await assert.rejects(anonymous.db(database).collection('visible').findOne(), denied);
    const docs = await collection.find().sort({_id: 1}).batchSize(1).toArray();
    assert.deepEqual(docs.map(doc => doc._id), [0, 1, 2, 3]);
    await assert.rejects(collection.insertOne({_id: 4}), denied);
    await assert.rejects(reader.db('outside').collection('hidden').findOne(), denied);
    await assert.rejects(narrow.db(database).collection('hidden').findOne(), denied);
    const writable = writer.db(database).collection('visible');
    assert.equal((await writable.updateOne({_id: 1}, {$set: {node: true}})).matchedCount, 1);
    assert.equal((await collection.findOne({_id: 1})).node, true);
    const status = await db.command({connectionStatus: 1});
    assert.deepEqual(status.authInfo.authenticatedUsers, [{user: 'reader', db: database}]);
    await db.command({logout: 1});
    await assert.rejects(collection.findOne(), denied);
} finally {
    await Promise.all([reader.close(), writer.close(), anonymous.close(), narrow.close()]);
}
