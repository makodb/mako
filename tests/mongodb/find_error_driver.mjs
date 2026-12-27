import assert from 'node:assert/strict';
import {Binary, Long, MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, maxPoolSize: 1,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('find_error_node');
    const projection = {_id: 1, r: {$divide: [1, '$n']}};
    const query = {$and: [{$or: [{_id: {$gte: 1, $lt: 61}}, {_id: {$gte: 71, $lt: 151}}]}, {_id: {$lte: 150}}]};
    const command = (kind, batch, filter = {}) => kind === 'find'
        ? {find: 'rows', filter, projection, batchSize: batch}
        : {aggregate: 'rows', pipeline: [{$match: filter}, {$project: projection}], cursor: {batchSize: batch}};
    try {
        for (const kind of ['find', 'aggregate']) {
            await db.dropDatabase();
            await db.collection('rows').insertMany([{_id: 1, n: 1}, {_id: 2, n: 0}]);
            const before = (await db.command({hello: 1})).connectionId;
            const initialPrefix = kind === 'find' ? 'Executor error during find command: find_error_node.rows' : 'PlanExecutor error during aggregation';
            await assert.rejects(db.command(command(kind, 101)),
                error => error.code === 2 && error.message === `${initialPrefix} :: caused by :: can't $divide by zero`);
            const {cursor} = await db.command(command(kind, 1), {promoteLongs: false});
            assert(cursor.id instanceof Long && !cursor.id.isZero());
            assert.equal(cursor.firstBatch.length, 1);
            await assert.rejects(db.command({getMore: cursor.id, collection: 'rows', batchSize: 1}),
                error => error.code === 2 && error.message === "Executor error during getMore :: caused by :: can't $divide by zero");
            await assert.rejects(db.command({getMore: cursor.id, collection: 'rows', batchSize: 1}), error => error.code === 43);
            assert.equal((await db.command({hello: 1})).connectionId, before);
            for (const warm of [0, 2]) {
                await db.dropDatabase();
                await db.collection('rows').insertMany(Array.from({length: 150}, (_, index) => ({_id: index + 1, n: 1})));
                for (let i = 0; i < warm; i++) {
                    const reply = await db.command(command(kind, 1000, query));
                    assert.equal(reply.cursor.firstBatch.length, 140);
                }
                await db.collection('rows').updateOne({_id: 90}, {$set: {n: 0}});
                const expected = warm ? "can't $divide by zero"
                    : "error while multiplanner was selecting best plan :: caused by :: can't $divide by zero";
                await assert.rejects(db.command(command(kind, 0, query)), error => error.code === 2 && error.message === expected);
            }
            await db.dropDatabase();
            await db.collection('rows').insertMany(Array.from({length: 150}, (_, index) => ({
                _id: index + 1, a: [-index - 1, index + 11], b: index + 1, n: index === 89 ? 0 : 1,
            })));
            await db.collection('rows').createIndex({a: 1, b: 1}, {name: 'candidate'});
            const residual = {$and: [{a: {$gt: 5, $lt: 0}}, {$expr: {$gt: [{$divide: [1, '$n']}, 0]}}]};
            await assert.rejects(db.command({...command(kind, 0, residual), hint: 'candidate'}),
                error => error.code === 2 && error.message === "error while multiplanner was selecting best plan :: caused by :: can't $divide by zero");
        }
        for (const batch of [0, 101]) {
            await db.dropDatabase();
            const context = (batch === 101 ? 'Executor error during find command: find_error_node.rows' : 'Executor error during getMore') + ' :: caused by :: ';
            const overhead = 55 + 'ConversionFailure'.length + 119 + Buffer.byteLength(context);
            const size = Math.floor((16793600 - overhead) / 2) + 1;
            await db.collection('rows').insertMany([{_id: 1, v: new Binary(Buffer.alloc(16, 0x61), 4)}, {_id: 2, v: new Binary(Buffer.alloc(size, 0x61))}]);
            const before = (await db.command({hello: 1})).connectionId;
            const opening = {find: 'rows', projection: {_id: 1, r: {$convert: {input: '$v', to: 'string', format: 'uuid'}}}, batchSize: batch};
            let cursor;
            if (batch === 0) {
                cursor = (await db.command(opening, {promoteLongs: false})).cursor;
                assert(cursor.id instanceof Long && !cursor.id.isZero());
            }
            await assert.rejects(db.command(cursor ? {getMore: cursor.id, collection: 'rows', batchSize: 2} : opening),
                error => error.code === 10334 && error.message.startsWith('BSONObj size: '));
            if (cursor) await assert.rejects(db.command({getMore: cursor.id, collection: 'rows'}), error => error.code === 43);
            assert.equal((await db.command({hello: 1})).connectionId, before);
        }
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node find and aggregate error phases, cursor cleanup and diagnostic bounds passed');
