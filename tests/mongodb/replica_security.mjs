import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {MongoClient} from 'mongodb';

const [seed, replicaSet] = process.argv.slice(2);
const client = new MongoClient(`mongodb://${seed}/`, {
    replicaSet,
    auth: {username: 'reader', password: readFileSync(0, 'utf8')},
    authSource: 'admin', authMechanism: 'SCRAM-SHA-256',
    serverSelectionTimeoutMS: 20000,
});

try {
    await client.connect();
    const rows = client.db('secure').collection('rows');
    const results = [];
    for (const readPreference of ['primary', 'secondary']) {
        const found = await rows.findOne({_id: 1}, {readPreference});
        assert.deepEqual(found, {_id: 1, n: 2});
        results.push(found);
    }
    await assert.rejects(rows.insertOne({_id: 11}), {code: 13});
    await assert.rejects(client.db('admin').command({replSetGetStatus: 1}), {code: 13});
    console.log(JSON.stringify(results));
} finally {
    await client.close();
}
