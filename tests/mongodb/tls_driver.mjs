import assert from 'node:assert/strict';
import {join} from 'node:path';
import {MongoClient} from 'mongodb';

const [, , addr, base, subject] = process.argv;
const common = {
    directConnection: true, retryWrites: false, maxPoolSize: 1,
    tls: true, tlsCAFile: join(base, 'ca.crt'), serverSelectionTimeoutMS: 5000,
};
const uri = 'mongodb://' + addr;
const certificate = new MongoClient(uri, {
    ...common, tlsCertificateKeyFile: join(base, 'reader.pem'),
    authSource: '$external', authMechanism: 'MONGODB-X509',
});
const scram = new MongoClient(uri, {
    ...common, authSource: 'authz_test', auth: {username: 'reader', password: 'example-only'},
    authMechanism: 'SCRAM-SHA-256', compressors: ['zlib'],
});
try {
    for (const connection of [certificate, scram]) {
        const db = connection.db('authz_test');
        const collection = db.collection('visible');
        assert.deepEqual(await collection.findOne(), {_id: 1});
        await assert.rejects(collection.insertOne({_id: 5}), error => error.code === 13);
        const state = await db.command({connectionStatus: 1});
        const expected = connection === certificate ?
            {user: subject, db: '$external'} : {user: 'reader', db: 'authz_test'};
        assert.deepEqual(state.authInfo.authenticatedUsers, [expected]);
    }
} finally {
    await Promise.all([certificate.close(), scram.close()]);
}
