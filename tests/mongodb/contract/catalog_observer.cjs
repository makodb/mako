'use strict'

const { MongoClient, MongoOperationTimeoutError, MongoInvalidArgumentError, MongoAPIError } = require('mongodb')
const { port, direct, request: req } = JSON.parse(require('node:fs').readFileSync(0, 'utf8'))
const { setTimeout: wait } = require('node:timers/promises')
const now = () => process.hrtime.bigint()
const micros = start => Number((now() - start) / 1000n)

async function catalog() {
  if (!direct || !Number.isInteger(port) || port <= 0 || port >= 65536) throw Error('private catalog endpoint')
  const client = new MongoClient('mongodb://127.0.0.1:' + port, {
    monitorCommands: true, directConnection: true, serverSelectionTimeoutMS: 6000
  })
  const sample = { commands: [], maxTimeMS: [], result: 'ok', kills: 0, killed: false, killFailures: 0 }
  const seen = []
  let cursor, id
  const db = client.db(req.database)
  try {
    await client.connect()
    await db.command({ ping: 1 })
    client.on('commandStarted', e => {
      if (e.commandName === 'killCursors') {
        sample.kills++
        return
      }
      if (e.commandName === 'endSessions') return
      sample.commands.push(e.databaseName === req.database ? e.commandName : 'other')
      sample.maxTimeMS.push(Object.hasOwn(e.command, 'maxTimeMS') ? Number(e.command.maxTimeMS) : null)
    })
    client.on('commandFailed', e => {
      if (e.commandName === 'killCursors') sample.killFailures++
    })
    client.on('commandSucceeded', e => {
      if (e.commandName === 'killCursors') {
        const killed = e.reply.cursorsKilled
        sample.killed = killed?.length === 1 && String(killed[0]) === id
      }
    })
    async function afterFirst(row) {
      seen.push(row?.name)
      sample.live = !!cursor.id && !cursor.id.isZero()
      id = String(cursor.id)
      const pause = now()
      await wait(req.pauseMS)
      sample.pauseUS = micros(pause)
    }
    try {
      cursor = req.command === 'listIndexes'
        ? db.collection(req.collection).listIndexes(req.options)
        : db.listCollections({}, req.options)
      if (req.mode === 'implicit') {
        for await (const row of cursor) {
          await afterFirst(row)
          break
        }
      } else {
        await afterFirst(await cursor.next())
        if (['close', 'override', 'bound'].includes(req.mode)) {
          const start = now()
          try {
            if (req.mode === 'override') await cursor.close({ timeoutMS: req.closeMS })
            else await cursor.close()
          } finally {
            sample.closeUS = micros(start)
          }
        } else {
          seen.push((await cursor.next())?.name)
          if (req.mode === 'buffered') seen.push((await cursor.next())?.name)
        }
      }
    } catch (error) {
      sample.result = error instanceof MongoOperationTimeoutError ? 'timeout'
        : (error instanceof MongoInvalidArgumentError || error instanceof MongoAPIError) &&
          /timeoutMS|timeoutMode/i.test(error.message) ? 'invalid' : 'other'
    }
    sample.count = seen.length
    sample.valid = seen.every(name => req.names.includes(name)) && new Set(seen).size === seen.length
    // Snapshot before the observer cleans up a still-open cursor.
    return JSON.stringify(sample)
  } finally {
    if (cursor) await cursor.close()
    await client.close()
  }
}

catalog().then(text => process.stdout.write(text), () => { process.exitCode = 1 })
