'use strict'
const { MongoClient, MongoServerError } = require('mongodb')
const { port, direct, request: req } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'))

async function observe() {
  if (!direct || !Number.isInteger(port) || port <= 0 || port >= 65536) throw Error('private endpoint')
  const client = new MongoClient('mongodb://127.0.0.1:' + port, {
    directConnection: true, serverSelectionTimeoutMS: 5000, monitorCommands: true, retryReads: false
  })
  const coll = client.db(req.database).collection(req.collection, {
    readConcern: { level: req.readConcern }, writeConcern: { w: req.writeConcern }
  })
  const sample = { events: [], outcomes: [], code: [], failures: [], succeeded: [],
    configured: coll.readConcern?.level === 'majority' && coll.writeConcern?.w === 'majority' }
  const { method, name, definition } = req
  const entry = { name, definition }
  const invoke = async () => {
    if (method === 'create') return coll.createSearchIndex(entry)
    if (method === 'many') return coll.createSearchIndexes([entry, { name: 'alt', definition }])
    if (method === 'update') return coll.updateSearchIndex(name, definition)
    if (method === 'drop' || method === 'drop_missing') return coll.dropSearchIndex(name)
    return (method === 'all' ? coll.listSearchIndexes() : coll.listSearchIndexes(name, req.options)).toArray()
  }
  try {
    await client.connect()
    client.on('commandStarted', e => {
      if (e.commandName === 'endSessions') return
      const { $db, $readPreference, $clusterTime, lsid, ...command } = e.command
      sample.events.push({ database: e.databaseName, command })
    })
    client.on('commandSucceeded', e => {
      if (e.commandName !== 'endSessions') sample.succeeded.push([Number(e.reply.ok), e.reply.code ?? null])
    })
    client.on('commandFailed', e => {
      if (e.commandName !== 'endSessions') sample.failures.push(e.failure.code)
    })
    for (let i = 0; i < req.install.mode.times; ++i) {
      try {
        const value = await invoke()
        const empty = value == null || (Array.isArray(value) && value.length === 0)
        sample.outcomes.push(empty ? 'suppressed' : 'other')
        sample.code.push(null)
      } catch (e) {
        sample.outcomes.push(e instanceof MongoServerError ? 'server' : 'other')
        sample.code.push(e instanceof MongoServerError ? e.code : null)
      }
    }
  } finally {
    await client.close()
  }
  return sample
}

observe().then(v => process.stdout.write(JSON.stringify(v)), () => { process.exitCode = 1 })
