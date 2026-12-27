import assert from 'node:assert/strict';
import {MongoClient, BSON} from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, monitorCommands: true,
    });
    const requests = []; const failures = [];
    client.on('commandStarted', event => requests.push({name:event.commandName, command:event.command}));
    client.on('commandFailed', event => failures.push({name:event.commandName,
        code:event.failure.code, message:event.failure.message}));
    await client.connect();
    const session = client.startSession();
    const db = client.db('transaction_command_node');
    const result = [];
    try {
        await db.dropDatabase();
        await db.collection('rows').insertOne({_id:0});
        for (const name of ['commitTransaction','abortTransaction']) {
            for (const [database, fields, code] of [
                ['admin',{},20], ['sample',{},20],
                ['admin',{recoveryToken:{recoveryShardId:'shard0'}},20],
                ['admin',{apiVersion:'1',apiStrict:true},20],
                ['sample',{help:true},20],
                ['admin',{recoveryToken:false},14],
            ]) {
                await assert.rejects(client.db(database).command({[name]:1,...fields},{session}), error => {
                    assert.equal(error.code,code);
                    result.push([name,error.code,error.codeName,error.message,error.errorLabels]);
                    return true;
                });
            }
            // Node treats these names as transaction commands even outside
            // startTransaction(), and attaches txnNumber and autocommit.
            const request = requests.findLast(event => event.name === name).command;
            assert.ok(BSON.Long.isLong(request.txnNumber));
            assert.equal(request.autocommit,false);
        }
        for (const ending of ['commitTransaction','abortTransaction']) {
            session.startTransaction();
            await assert.rejects(db.collection('rows').insertOne({_id:1},{session}), error => {
                assert.equal(error.message,'This MongoDB deployment does not support retryable writes. Please add retryWrites=false to your connection string.');
                assert.equal(error.originalError?.code,20);
                assert.equal(error.originalError.codeName,'IllegalOperation');
                assert.equal(error.originalError.message,'Transaction numbers are only allowed on a replica set member or mongos');
                result.push([error.message,error.originalError.code,error.originalError.codeName,error.originalError.message]);
                return true;
            });
            const before = failures.length;
            if (ending === 'commitTransaction') {
                await assert.rejects(session.commitTransaction(), error => {
                    assert.equal(error.code,20);
                    result.push([error.code,error.codeName,error.message,error.errorLabels]);
                    return true;
                });
            } else {
                await session.abortTransaction();
            }
            const failed = failures.slice(before).filter(event => event.name === ending);
            assert.ok(failed.length > 0 && failed.every(event => event.code === 20));
            result.push(failed);
            const request = requests.findLast(event => event.name === ending).command;
            assert.deepEqual(BSON.serialize(request.lsid),BSON.serialize(session.id));
            assert.equal(request.autocommit,false);
            assert.ok(BSON.Long.isLong(request.txnNumber));
        }
        assert.deepEqual(await db.collection('rows').find().toArray(),[{_id:0}]);
    } finally {
        await session.endSession();
        await db.dropDatabase();
        await client.close();
    }
    results.push(result);
}
assert.deepEqual(results[0],results[1]);
console.log('Node standalone transaction endings, strict API, recovery tokens, transaction metadata and failure events passed');
