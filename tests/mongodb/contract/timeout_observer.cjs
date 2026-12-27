'use strict'

const fs = require('node:fs')
const { MongoClient, MongoOperationTimeoutError, MongoInvalidArgumentError, MongoServerError } = require('mongodb')
const { port, direct, request: req } = JSON.parse(fs.readFileSync(0, 'utf8'))

function elapsedUS(start) {
  return Number((process.hrtime.bigint() - start + 999n) / 1000n)
}

async function transaction(client) {
  const events = []
  for (const state of ['started', 'succeeded', 'failed']) {
    const key = 'command' + state[0].toUpperCase() + state.slice(1)
    client.on(key, ev => {
      if (['insert', 'abortTransaction'].includes(ev.commandName)) {
        events.push(ev.commandName + '.' + state)
      }
    })
  }
  const callback = req.mode === 'callback'
  const collection = client.db(req.database).collection(req.collection)
  const insert = session => collection.insertOne({ ...req.document }, { session })
  const session = client.startSession(req.mode === 'session' ? { defaultTimeoutMS: req.timeoutMS } : {})
  try {
    if (!callback) {
      session.startTransaction()
      await insert(session)
      if (events.join(',') !== 'insert.started,insert.succeeded') throw new Error('missing setup')
      events.length = 0
    }
    let result = 'success'
    const start = process.hrtime.bigint()
    try {
      if (callback) {
        await session.withTransaction(insert)
      } else {
        await session.endSession(req.mode === 'operation' ? { timeoutMS: req.timeoutMS } : {})
      }
    } catch (error) {
      result = error instanceof MongoOperationTimeoutError ? 'timeout' : 'other'
    }
    const sample = { elapsedUS: elapsedUS(start), result, events: [...events] }
    if (!callback) sample.abortStarted = events.includes('abortTransaction.started')
    return sample
  } finally {
    if (!session.hasEnded) await session.endSession()
  }
}

async function tailable(client) {
  const sample = { commands: [], maxTimeMS: [], nonzero: false, first: false, beforeMore: false }
  const commands = sample.commands
  client.on('commandStarted', ev => {
    if (['find', 'getMore'].includes(ev.commandName)) {
      const name = ev.commandName === 'find' ? ev.command.find : ev.command.collection
      const local = ev.databaseName === req.database && name === req.collection
      commands.push(local ? ev.commandName : 'other')
      sample.maxTimeMS.push(Object.hasOwn(ev.command, 'maxTimeMS'))
    }
  })
  let cursor
  try {
    cursor = client.db(req.database).collection(req.collection).find({}, req.cursor)
    const doc = await cursor.next()
    sample.first = doc?.x === 1
    sample.nonzero = !!cursor.id && !cursor.id.isZero()
    sample.beforeMore = commands.join(',') === 'find'
    if (req.install && sample.first && sample.nonzero) await cursor.next()
    sample.result = 'success'
  } catch (error) {
    if (error instanceof MongoInvalidArgumentError) sample.result = 'invalid'
    else if (error instanceof MongoOperationTimeoutError) sample.result = 'timeout'
    else if (error instanceof MongoServerError) {
      sample.result = 'serverError'
      sample.code = error.code
    } else sample.result = 'other'
  } finally {
    if (cursor) await cursor.close()
  }
  return sample
}

async function keyVault(uri, options) {
  const { ClientEncryption } = require('mongodb')
  const internal = new MongoClient(uri, options)
  const [database, name] = req.keyVault.split('.')
  const db = internal.db(database)
  const events = []
  const subtypes = []
  const out = { ready: false, timeout: false, reopened: false, events, subtypes, faults: 0 }
  let client
  let encryption
  async function open() {
    client = new MongoClient(uri, { ...options, timeoutMS: req.timeoutMS })
    client.on('commandStarted', ev => {
      if (['find', 'insert'].includes(ev.commandName)) {
        const here = ev.databaseName === database && ev.command[ev.commandName] === name
        events.push(here ? ev.commandName : 'other')
      }
    })
    await client.connect()
    encryption = new ClientEncryption(client, {
      keyVaultNamespace: req.keyVault,
      kmsProviders: { local: { key: Buffer.from(req.masterKey, 'base64') } }
    })
  }
  try {
    await db.dropCollection(name)
    await db.createCollection(name)
    await open()
    let keyId
    let ciphertext
    const encrypt = () => encryption.encrypt(req.value, { keyId, algorithm: req.algorithm })
    if (req.action !== 'create') {
      keyId = await encryption.createDataKey('local')
      subtypes.push(keyId.sub_type)
    }
    if (req.action === 'decrypt') {
      ciphertext = await encrypt()
      subtypes.push(ciphertext.sub_type)
      await client.close()
      encryption = undefined
      await open()
      out.reopened = true
    }
    out.ready = true
    events.length = 0
    const admin = internal.db('admin')
    const before = await admin.command(req.install)
    try {
      if (req.action === 'create') await encryption.createDataKey('local')
      if (req.action === 'encrypt') await encrypt()
      if (req.action === 'decrypt') await encryption.decrypt(ciphertext)
    } catch (error) {
      out.timeout = error instanceof MongoOperationTimeoutError
    } finally {
      const after = await admin.command(req.off)
      out.faults = Number(after.count) - Number(before.count)
    }
    return out
  } catch (error) {
    // A timeout creating the input fixture cannot satisfy a later read predicate.
    if (out.ready || !(error instanceof MongoOperationTimeoutError)) throw error
    return out
  } finally {
    if (client) await client.close()
    await internal.close()
  }
}

async function observe() {
  if (!Number.isInteger(port) || port < 1 || port > 65535 || typeof direct !== 'boolean') {
    throw new Error('private endpoint required')
  }
  const options = {
    monitorCommands: true,
    serverSelectionTimeoutMS: 6000,
    directConnection: direct,
    readConcern: { level: req.options.readConcernLevel },
    writeConcern: { w: req.options.w },
    readPreference: req.options.readPreference
  }
  if (req.cursor || ['client', 'callback'].includes(req.mode)) options.timeoutMS = req.timeoutMS
  const uri = 'mongodb://127.0.0.1:' + port
  if (req.keyVault) return keyVault(uri, options)
  const client = new MongoClient(uri, options)
  try {
    if (req.cursor) {
      await client.connect()
      return await tailable(client)
    }
    return await transaction(client)
  } finally {
    await client.close()
  }
}

observe().then(sample => process.stdout.write(JSON.stringify(sample))).catch(error => {
  process.stderr.write(error.name)
  process.exitCode = 1
})
