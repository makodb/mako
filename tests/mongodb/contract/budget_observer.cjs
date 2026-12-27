'use strict'

const { MongoClient, MongoOperationTimeoutError, MongoInvalidArgumentError,
  MongoParseError, MongoAPIError, MongoServerError } = require('mongodb')
const { port, direct, request: req } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'))

async function observe() {
  if (!direct || !Number.isInteger(port) || port <= 0 || port >= 65536) throw Error('private endpoint')
  const levels = req.levels
  const sample = { result: 'ok', commands: [], maxTimeMS: [], valid: false, timerOverflow: false }
  process.on('warning', warning => {
    if (warning.name === 'TimeoutOverflowWarning') sample.timerOverflow = true
  })
  let client, start
  try {
    client = new MongoClient('mongodb://127.0.0.1:' + port, {
      monitorCommands: true, retryReads: false, serverSelectionTimeoutMS: 5000,
      directConnection: true, ...levels.client
    })
    const db = client.db(req.database, levels.database)
    const coll = db.collection(req.collection, levels.collection)
    await client.connect()
    await client.db('admin').command({ ping: 1 }, { timeoutMS: 5000 })
    client.on('commandStarted', e => {
      if (e.commandName === 'endSessions') return
      const local = e.databaseName === req.database && e.command[e.commandName] === req.collection
      sample.commands.push(local ? e.commandName : 'other')
      sample.maxTimeMS.push(Object.hasOwn(e.command, 'maxTimeMS') ? Number(e.command.maxTimeMS) : null)
    })
    start = process.hrtime.bigint()
    if (req.pipeline) {
      const rows = await coll.aggregate(req.pipeline, levels.operation).toArray()
      sample.valid = rows.length === 0
    } else {
      const row = await coll.findOne({ _id: 7 }, levels.operation)
      sample.valid = row?._id === 7 && row.value === 'seven'
    }
  } catch (e) {
    const option = e instanceof MongoParseError || e instanceof MongoInvalidArgumentError ||
      e instanceof MongoAPIError || e instanceof RangeError
    if (option && /timeout|duration/i.test(e.message)) sample.result = 'client'
    else if (e instanceof MongoOperationTimeoutError) sample.result = 'timeout'
    else if (e instanceof MongoServerError) {
      sample.result = 'server'
      sample.code = e.code
    }
    else sample.result = 'other'
  } finally {
    if (start !== undefined) sample.elapsedUS = Number((process.hrtime.bigint() - start) / 1000n)
    if (client) await client.close()
  }
  sample.finite = sample.maxTimeMS.some(n => n != null && n > 0)
  await new Promise(resolve => setImmediate(resolve))
  return sample
}

observe().then(v => process.stdout.write(JSON.stringify(v)), () => { process.exitCode = 1 })
