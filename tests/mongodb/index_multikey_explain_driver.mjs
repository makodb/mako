import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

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
    const db = client.db('index_multikey_explain_node');
    const results = [];
    async function observe(cursor, verbosity) {
        const before = commands.length;
        const reply = await cursor.explain(verbosity);
        await cursor.close();
        assert.equal(reply.ok, 1);
        assert.equal(reply.queryPlanner.winningPlan.isCached, false);
        assert.deepEqual(reply.queryPlanner.rejectedPlans, []);
        assert.equal(commands.slice(before).filter(event => event.commandName === 'getMore').length, 0);
        const sent = commands.findLast(event => event.commandName === 'explain').command;
        assert.ok(sent.lsid);
        assert.equal(sent.apiVersion, '1');
        let scan = reply.queryPlanner.winningPlan;
        while (scan.inputStage) scan = scan.inputStage;
        assert.equal(scan.stage, 'IXSCAN');
        assert.equal(scan.isMultiKey, true);
        assert.deepEqual(scan.multiKeyPaths.k, ['k']);
        if ('p' in scan.keyPattern) assert.deepEqual(scan.multiKeyPaths.p, []);
        const result = {query: reply.queryPlanner.parsedQuery, plan: stage(reply.queryPlanner.winningPlan)};
        if (verbosity !== 'queryPlanner') {
            const stats = reply.executionStats;
            assert.equal(stats.executionSuccess, true);
            result.execution = {
                nReturned: stats.nReturned, totalKeysExamined: stats.totalKeysExamined,
                totalDocsExamined: stats.totalDocsExamined, stages: stage(stats.executionStages),
            };
            if (verbosity === 'allPlansExecution') assert.deepEqual(stats.allPlansExecution, []);
        } else assert.equal('executionStats' in reply, false);
        results.push(result);
        return scan;
    }
    try {
        for (const key of [{k: 1}, {p: 1, k: -1}]) {
            for (const options of [{}, {sparse: true}, {partialFilterExpression: {m: 1}}]) {
                await db.dropDatabase();
                const rows = db.collection('rows');
                await rows.insertMany([
                    {_id: 0, p: 0, m: 1, v: 0},
                    {_id: 1, k: [1, 1, 3], p: 1, m: 1, v: 1},
                    {_id: 2, k: [2, 3], p: 0, m: 1, v: 2},
                    {_id: 3, k: 1, p: 1, m: 1, v: 3},
                    {_id: 4, k: 4, p: 0, m: 1, v: 4},
                    {_id: 5, k: [1, 4], p: 1, m: 0, v: 5},
                ]);
                await rows.createIndex(key, {name: 'candidate', ...options});
                for (const state of [0, 1, 2]) {
                    if (state === 1) await rows.deleteMany({_id: {$in: [1, 2, 5]}});
                    if (state === 2) await rows.deleteMany({});
                    for (const query of [{m: 1}, {k: {$in: [1, 3]}, m: 1}, {p: 1, k: 2, m: 1}]) {
                        for (const paging of [false, true]) {
                            for (const verbosity of ['queryPlanner', 'executionStats', 'allPlansExecution']) {
                                const cursor = rows.find(query, {session}).hint('candidate').project({_id: 1, k: 1, p: 1});
                                if (paging) cursor.skip(1).limit(2);
                                await observe(cursor, verbosity);
                            }
                        }
                    }
                    if (key.k === 1) {
                        for (const direction of [1, -1]) {
                            const cursor = rows.find({m: 1}, {session}).hint('candidate')
                                .sort({k: direction}).skip(1).limit(2).project({_id: 1, k: 1});
                            const scan = await observe(cursor, 'executionStats');
                            assert.equal(scan.direction, direction === 1 ? 'forward' : 'backward');
                        }
                    }
                    assert.equal(await rows.countDocuments(), [6, 3, 0][state]);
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
assert.equal(observations[0].length, 342);
assert.deepEqual(observations[0], observations[1]);
console.log('Node multikey explain paths, duplicate counters, deletion history, reverse scans and sessions passed');
