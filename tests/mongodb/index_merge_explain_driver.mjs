import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

function stage(node) {
    const result = {};
    for (const [key, value] of Object.entries(node)) {
        if (['executionTimeMillisEstimate', 'needYield', 'saveState', 'restoreState'].includes(key)) {
            assert.ok(Number.isInteger(value) && value >= 0);
        } else if (key === 'inputStage') result[key] = stage(value);
        else if (key === 'inputStages') result[key] = value.map(stage);
        else result[key] = value;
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
    const db = client.db('index_merge_explain_node');
    const results = [];
    let explainCount = 0;
    let findCount = 0;
    try {
        for (const key of [{p: 1, k: 1}, {p: -1, k: -1}, {p: 1, q: 1, k: -1}]) {
            for (const options of [{}, {sparse: true}, {partialFilterExpression: {m: 1}}]) {
                for (const state of [0, 1, 2]) {
                    await db.dropDatabase();
                    await db.createCollection('rows');
                    const rows = db.collection('rows');
                    if (state) {
                        const documents = [3, 1, 2, 1, 4, 2, 5, 0].map((k, i) => ({
                            _id: i, k, p: state === 2 && [0, 3, 5].includes(i) ? [0, 2] : [0, 2, 1, 2, 0, 2, 0, 1][i],
                            q: [1, 3, 2, 1, 3, 1, 2, 3][i], m: i === 4 ? 0 : 1, v: i,
                        }));
                        await rows.insertMany(documents.reverse());
                    }
                    await rows.createIndex(key, {name: 'candidate', ...options});
                    for (const suffix of [{}, {k: {$gte: 1, $lt: 4}}, {$expr: false}]) {
                        const query = {p: {$in: [0, 2]}, m: 1, ...suffix};
                        if ('q' in key) query.q = {$in: [1, 3]};
                        for (const direction of [1, -1]) {
                            for (const paging of [false, true]) {
                                function cursor() {
                                    const value = rows.find(query, {session, batchSize: 1}).hint('candidate')
                                        .sort({k: direction}).project({_id: 1, p: 1, k: 1, out: {$add: ['$v', 1]}});
                                    if (paging) value.skip(1).limit(2);
                                    return value;
                                }
                                for (const verbosity of ['queryPlanner', 'executionStats', 'allPlansExecution']) {
                                    const before = commands.length;
                                    const value = cursor();
                                    const reply = await value.explain(verbosity);
                                    await value.close();
                                    assert.equal(reply.ok, 1);
                                    assert.equal(reply.queryPlanner.winningPlan.isCached, false);
                                    assert.deepEqual(reply.queryPlanner.rejectedPlans, []);
                                    assert.equal(commands.slice(before).filter(event => event.commandName === 'getMore').length, 0);
                                    const sent = commands.findLast(event => event.commandName === 'explain').command;
                                    assert.ok(sent.lsid);
                                    assert.equal(sent.apiVersion, '1');
                                    let merge = reply.queryPlanner.winningPlan;
                                    while (merge.inputStage) merge = merge.inputStage;
                                    assert.equal(merge.stage, 'SORT_MERGE');
                                    assert.deepEqual(merge.sortPattern, {k: direction});
                                    assert.equal(merge.inputStages.length, 'q' in key ? 4 : 2);
                                    for (const scan of merge.inputStages) {
                                        assert.equal(scan.stage, 'IXSCAN');
                                        assert.equal(scan.isMultiKey, state === 2);
                                        assert.deepEqual(scan.multiKeyPaths.p, state === 2 ? ['p'] : []);
                                        assert.equal(scan.indexName, 'candidate');
                                    }
                                    const result = {query: reply.queryPlanner.parsedQuery, plan: stage(reply.queryPlanner.winningPlan)};
                                    if (verbosity === 'queryPlanner') assert.equal('executionStats' in reply, false);
                                    else {
                                        const stats = reply.executionStats;
                                        assert.equal(stats.executionSuccess, true);
                                        result.execution = {
                                            nReturned: stats.nReturned, totalKeysExamined: stats.totalKeysExamined,
                                            totalDocsExamined: stats.totalDocsExamined, stages: stage(stats.executionStages),
                                        };
                                        if (verbosity === 'allPlansExecution') assert.deepEqual(stats.allPlansExecution, []);
                                    }
                                    results.push(result);
                                    explainCount++;
                                }
                                results.push(await cursor().toArray());
                                findCount++;
                            }
                        }
                    }
                    assert.equal(await rows.countDocuments(), state ? 8 : 0);
                }
            }
        }
        assert.equal(explainCount, 972);
        assert.equal(findCount, 324);
    } finally {
        await db.dropDatabase();
        await session.endSession();
        await client.close();
    }
    observations.push(results);
}
assert.equal(observations[0].length, 1296);
assert.deepEqual(observations[0], observations[1]);
console.log('Node merged index explain branches, ties, duplicate work, pagination and sessions passed');
