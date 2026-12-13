import assert from 'node:assert/strict';
import {Long, MongoClient} from 'mongodb';

function stage(node) {
    const result = {};
    for (const [key, value] of Object.entries(node)) {
        if (['executionTimeMillisEstimate', 'needYield', 'saveState', 'restoreState'].includes(key)) {
            assert.ok(Number.isInteger(value) && value >= 0);
        } else result[key] = key === 'inputStage' ? stage(value) : value;
    }
    return result;
}

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, monitorCommands: true,
        serverApi: {version: '1', strict: false},
    });
    const commands = [];
    client.on('commandStarted', event => commands.push(event));
    await client.connect();
    const session = client.startSession();
    const db = client.db('array_access_diagnostic_node');
    const results = [];
    async function record(operation) {
        const before = commands.length;
        let result;
        try { result = {value: await operation()}; }
        catch (error) {
            assert.equal(error.name, 'MongoServerError');
            result = {code: error.code, codeName: error.codeName, message: error.message};
        }
        const sent = commands.slice(before).filter(event => ['find', 'aggregate', 'update', 'explain'].includes(event.commandName));
        assert.ok(sent.length);
        for (const event of sent) {
            assert.ok(event.command.lsid);
            assert.equal(event.command.apiVersion, '1');
        }
        results.push(result);
        return result;
    }
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        const values = [true, 1, 'x', {}, [], [1, 2], null];
        const indices = [0, 'x', 0.5, Long.fromString('2147483648'), NaN, Infinity, null];
        for (const operator of ['$arrayElemAt', '$first', '$last']) {
            for (const value of values) {
                for (const index of operator === '$arrayElemAt' ? indices : [0]) {
                    await rows.replaceOne({_id: 1}, {_id: 1, v: value, idx: index}, {upsert: true});
                    for (const literal of [false, true]) {
                        const left = literal ? {$literal: value} : '$v';
                        const right = literal ? {$literal: index} : '$idx';
                        const expression = {[operator]: operator === '$arrayElemAt' ? [left, right] : left};
                        const projection = {_id: 1, out: expression};
                        await record(() => rows.find({}, {session, batchSize: 1000}).project(projection).toArray());
                        await record(() => rows.aggregate([{$project: projection}], {session, batchSize: 1000}).toArray());
                    }
                }
            }
        }
        for (const operator of ['$arrayElemAt', '$first', '$last']) {
            for (const value of [true, 'x']) {
                await rows.replaceOne({_id: 1}, {_id: 1, v: value});
                for (const literal of [false, true]) {
                    const left = literal ? {$literal: value} : '$v';
                    const expression = {[operator]: operator === '$arrayElemAt' ? [left, 0] : left};
                    const result = await record(() => rows.updateOne({_id: 1}, [{$set: {out: expression}}], {session}));
                    assert.equal(result.code, 28689);
                    assert.equal('out' in await rows.findOne({_id: 1}), false);
                }
            }
        }
        for (const kind of [0, 1, 2]) {
            await db.dropDatabase();
            await rows.insertMany([
                {_id: 0, k: kind === 2 ? [2.1, 3.1] : 2.1, v: 1, m: 1},
                {_id: 1, k: kind === 2 ? [2.9, 3.9] : 2.9, v: [1, 2], m: 1},
            ]);
            await rows.createIndex({k: kind === 1 ? 'hashed' : 1}, {name: 'candidate'});
            for (const operator of ['$arrayElemAt', '$first', '$last']) {
                const expression = {[operator]: operator === '$arrayElemAt' ? ['$v', 0] : '$v'};
                for (const filter of [false, true]) {
                    for (const paging of [false, true]) {
                        for (const verbosity of ['queryPlanner', 'executionStats', 'allPlansExecution']) {
                            const query = {k: {$in: [2.1, 2.9]}, m: 1};
                            if (filter) query.$expr = expression;
                            const cursor = rows.find(query, {session}).hint('candidate');
                            if (!filter) cursor.project({_id: 1, out: expression});
                            if (paging) cursor.skip(1).limit(1);
                            const before = commands.length;
                            await record(async () => {
                                const reply = await cursor.explain(verbosity);
                                assert.equal(reply.ok, 1);
                                const result = {query: reply.queryPlanner.parsedQuery, plan: stage(reply.queryPlanner.winningPlan)};
                                if (verbosity !== 'queryPlanner') {
                                    const stats = {...reply.executionStats};
                                    delete stats.executionTimeMillis;
                                    stats.executionStages = stage(stats.executionStages);
                                    result.execution = stats;
                                } else assert.equal('executionStats' in reply, false);
                                return result;
                            });
                            await cursor.close();
                            assert.equal(commands.slice(before).filter(event => event.commandName === 'getMore').length, 0);
                        }
                    }
                }
            }
        }
    } finally {
        await db.dropDatabase();
        await session.endSession();
        await client.close();
    }
    observations.push(results);
}
assert.equal(observations[0].length, 372);
assert.deepEqual(observations[0], observations[1]);
console.log('Node array access diagnostic types, index errors, write rollback, explain failures and sessions passed');
