import mysql, { type RowDataPacket, type ResultSetHeader, type FieldPacket, type PoolOptions } from 'mysql2/promise'
import { v4 as uuidv4 } from 'uuid'
import { queryStreamCapped as runMysqlQueryStreamCapped } from './mysqlQueryStream'
import {
  assertIdent,
  cancelledError,
  clampQueryLimits,
  quoteIdentMysql,
  sanitizeCancelError,
  serializeCell,
  validateSqlInput,
} from '../common'
import { planSqlRowLimit } from '../sql/sqlLimit'
import { runSqlBatch } from '../sql/sqlBatch'
import {
  applyTxCommand,
  classifyTxStatement,
  splitExecutableSql,
} from '../../../shared/sqlStatement'
import { buildWhereClauseMysql } from '../browse/browseFilter'
import { BrowseCountCache } from '../browse/browsePagination'
import type { DbDriver, DbExportStreamHandlers } from '../driver'
import type {
  DbBrowseOptions,
  DbCancelResult,
  DbColumnInfo,
  DbConnection,
  DbExportFormat,
  DbIndexInfo,
  DbQueryOptions,
  DbQueryResult,
  DbSessionInfo,
  DbTableBrowseResult,
  DbTableInfo,
  DbTestParams,
  DbTestResult,
  DbTransactionState,
} from '../types'
import { resolveSslConfig } from '../types'
import { mapMysqlExtraOptions } from '../../../shared/dbConnectionUrl'
import {
  CONTROL_CONNECT_TIMEOUT_MS,
  CONTROL_QUERY_TIMEOUT_MS,
  type ActiveQuery,
  type LiveSession,
  type PinnedClient,
  type MysqlBrowseHost,
  type MysqlControlConnection,
} from './mysqlTypes'
import * as mysqlBrowse from './mysqlBrowse'
import { t } from '../../i18n'

export type { MysqlControlConnection }

export class MySqlDriver implements DbDriver {
  readonly engine = 'mysql' as const

  private sessions = new Map<string, LiveSession>()
  private activeQueries = new Map<string, ActiveQuery>()
  private countCache = new BrowseCountCache()
  /** In-flight background COUNT keys — dedupe concurrent warmers */
  private countWarmInflight = new Set<string>()
  /** sessionId\0clientKey -> pinned connection held for explicit transactions */
  private pinnedClients = new Map<string, PinnedClient>()

  private browseHost(): MysqlBrowseHost {
    return {
      sessions: this.sessions,
      countCache: this.countCache,
      countWarmInflight: this.countWarmInflight,
      requireSession: (sessionId) => this.requireSession(sessionId),
    }
  }

  async connect(conn: DbConnection): Promise<DbSessionInfo> {
    const extras = mapMysqlExtraOptions(conn.extraOptions)
    let ssl = resolveSslConfig(conn.ssl, conn.sslOptions)
    if (extras.sslEnabled === true && !ssl) {
      ssl = { rejectUnauthorized: false }
    }
    if (extras.sslEnabled === false) ssl = false
    const password = conn.password || ''
    const poolOptions: PoolOptions = {
      host: conn.host,
      port: conn.port || 3306,
      user: conn.username,
      password,
      database: conn.database || undefined,
      ssl: ssl || undefined,
      waitForConnections: true,
      connectionLimit: 5,
      enableKeepAlive: true,
      connectTimeout: extras.connectTimeout ?? 15_000,
      dateStrings: extras.dateStrings ?? false,
      supportBigNumbers: true,
      bigNumberStrings: true,
      ...(extras.timezone ? { timezone: extras.timezone } : {}),
      ...(extras.charset ? { charset: extras.charset } : {}),
      ...(extras.allowPublicKeyRetrieval != null
        ? ({ allowPublicKeyRetrieval: extras.allowPublicKeyRetrieval } as any)
        : {}),
    }
    const pool = mysql.createPool(poolOptions)

    let serverVersion = ''
    let currentDb: string | null = conn.database || null
    try {
      const [rows] = await pool.query<RowDataPacket[]>('SELECT VERSION() AS v, DATABASE() AS db')
      serverVersion = String(rows[0]?.v || '')
      if (rows[0]?.db != null) currentDb = String(rows[0].db)
    } catch (err) {
      try {
        await pool.end()
      } catch {}
      throw err
    }

    const sessionId = uuidv4()
    this.sessions.set(sessionId, {
      id: sessionId,
      connectionId: conn.id,
      connectionName: conn.name,
      profileUpdatedAt: conn.updatedAt,
      host: conn.host,
      port: conn.port || 3306,
      username: conn.username,
      database: currentDb,
      serverVersion,
      password,
      ssl,
      pool,
      poolOptions,
    })

    return this.toInfo(this.sessions.get(sessionId)!)
  }

  /**
   * Dedicated short-lived connection for KILL QUERY.
   * Never uses the business pool (which may be fully saturated by long queries).
   * Overridable for tests.
   */
  protected async openControlConnection(session: LiveSession): Promise<MysqlControlConnection> {
    return mysql.createConnection({
      host: session.host,
      port: session.port,
      user: session.username,
      password: session.password,
      ssl: session.ssl || undefined,
      connectTimeout: CONTROL_CONNECT_TIMEOUT_MS,
    })
  }

  async test(conn: DbTestParams): Promise<DbTestResult> {
    const start = Date.now()
    let connection: mysql.Connection | null = null
    try {
      const extras = mapMysqlExtraOptions(conn.extraOptions)
      let ssl = resolveSslConfig(conn.ssl, conn.sslOptions)
      if (extras.sslEnabled === true && !ssl) ssl = { rejectUnauthorized: false }
      if (extras.sslEnabled === false) ssl = false
      connection = await mysql.createConnection({
        host: conn.host,
        port: conn.port || 3306,
        user: conn.username,
        password: conn.password || '',
        database: conn.database || undefined,
        ssl: ssl || undefined,
        connectTimeout: extras.connectTimeout ?? 12_000,
        ...(extras.timezone ? { timezone: extras.timezone } : {}),
        ...(extras.charset ? { charset: extras.charset } : {}),
        ...(extras.allowPublicKeyRetrieval != null
          ? ({ allowPublicKeyRetrieval: extras.allowPublicKeyRetrieval } as any)
          : {}),
      })
      const [rows] = await connection.query<RowDataPacket[]>('SELECT VERSION() AS v')
      return {
        ok: true,
        latencyMs: Date.now() - start,
        serverVersion: String(rows[0]?.v || ''),
      }
    } catch (err: any) {
      return { ok: false, error: err?.message || String(err) }
    } finally {
      try {
        await connection?.end()
      } catch {}
    }
  }

  async disconnect(sessionId: string): Promise<void> {
    const session = this.sessions.get(sessionId)
    if (!session) return
    // Cancel while session/pool still available for KILL QUERY
    await this.cancelAllQueries(sessionId)
    await this.releaseAllClients(sessionId)
    this.sessions.delete(sessionId)
    this.countCache.invalidateSession(sessionId)
    // Drop inflight warm keys for this session so they cannot re-touch a closed pool
    for (const key of [...this.countWarmInflight]) {
      if (key.startsWith(`${sessionId}\0`)) this.countWarmInflight.delete(key)
    }
    try {
      await session.pool.end()
    } catch {}
  }

  private pinKey(sessionId: string, clientKey: string): string {
    return `${sessionId}\0${clientKey}`
  }

  getTransactionState(sessionId: string, clientKey: string): DbTransactionState {
    const pin = this.pinnedClients.get(this.pinKey(sessionId, clientKey))
    if (!pin || pin.sessionId !== sessionId) {
      return { clientKey, inTransaction: false, autocommit: true }
    }
    return {
      clientKey,
      inTransaction: pin.inTransaction,
      autocommit: !pin.inTransaction,
    }
  }

  async beginTransaction(
    sessionId: string,
    clientKey: string,
    database?: string,
  ): Promise<DbTransactionState> {
    if (typeof clientKey !== 'string' || !clientKey.trim()) {
      throw new Error('Invalid client key')
    }
    const key = clientKey.trim()
    const session = this.requireSession(sessionId)
    const existing = this.pinnedClients.get(this.pinKey(sessionId, key))
    if (existing?.inTransaction) {
      return this.getTransactionState(sessionId, key)
    }
    if (existing) {
      await this.releaseClient(sessionId, key)
    }
    const conn = await session.pool.getConnection()
    try {
      const useDb =
        typeof database === 'string' && database.trim() ? database.trim() : null
      if (useDb) {
        assertIdent(useDb)
        await conn.query(`USE ${quoteIdentMysql(useDb)}`)
      }
      await conn.query('SET autocommit = 0')
      await conn.query('START TRANSACTION')
      this.pinnedClients.set(this.pinKey(sessionId, key), {
        sessionId,
        clientKey: key,
        conn,
        inTransaction: true,
        database: useDb || session.database,
      })
      return { clientKey: key, inTransaction: true, autocommit: false }
    } catch (err) {
      try {
        await conn.query('SET autocommit = 1')
      } catch {}
      try {
        conn.release()
      } catch {}
      throw err
    }
  }

  /** Never release a connection that may still be in TX or protocol-broken. */
  private discardMysqlConn(conn: mysql.PoolConnection): void {
    try {
      ;(conn as any).destroy?.()
    } catch {
      try {
        conn.release()
      } catch {}
    }
  }

  async commitTransaction(sessionId: string, clientKey: string): Promise<DbTransactionState> {
    const key = typeof clientKey === 'string' ? clientKey.trim() : ''
    const pin = this.pinnedClients.get(this.pinKey(sessionId, key))
    if (!pin || pin.sessionId !== sessionId) {
      return { clientKey: key, inTransaction: false, autocommit: true }
    }
    this.pinnedClients.delete(this.pinKey(sessionId, key))
    try {
      await pin.conn.query('COMMIT')
      await pin.conn.query('SET autocommit = 1')
      try {
        pin.conn.release()
      } catch {}
      return { clientKey: key, inTransaction: false, autocommit: true }
    } catch (err) {
      // TX or session may be corrupt — never return to pool
      this.discardMysqlConn(pin.conn)
      throw err
    }
  }

  async rollbackTransaction(sessionId: string, clientKey: string): Promise<DbTransactionState> {
    const key = typeof clientKey === 'string' ? clientKey.trim() : ''
    const pin = this.pinnedClients.get(this.pinKey(sessionId, key))
    if (!pin || pin.sessionId !== sessionId) {
      return { clientKey: key, inTransaction: false, autocommit: true }
    }
    this.pinnedClients.delete(this.pinKey(sessionId, key))
    try {
      await pin.conn.query('ROLLBACK')
      await pin.conn.query('SET autocommit = 1')
      try {
        pin.conn.release()
      } catch {}
      return { clientKey: key, inTransaction: false, autocommit: true }
    } catch (err) {
      this.discardMysqlConn(pin.conn)
      throw err
    }
  }

  async releaseClient(sessionId: string, clientKey: string): Promise<void> {
    const key = typeof clientKey === 'string' ? clientKey.trim() : ''
    const pin = this.pinnedClients.get(this.pinKey(sessionId, key))
    if (!pin || pin.sessionId !== sessionId) return
    this.pinnedClients.delete(this.pinKey(sessionId, key))
    let ok = false
    try {
      if (pin.inTransaction) {
        await pin.conn.query('ROLLBACK')
      }
      await pin.conn.query('SET autocommit = 1')
      ok = true
    } catch {
      ok = false
    }
    if (ok) {
      try {
        pin.conn.release()
      } catch {}
    } else {
      this.discardMysqlConn(pin.conn)
    }
  }

  async releaseAllClients(sessionId: string): Promise<void> {
    const keys = [...this.pinnedClients.entries()]
      .filter(([, p]) => p.sessionId === sessionId)
      .map(([, p]) => p.clientKey)
    for (const k of keys) {
      await this.releaseClient(sessionId, k)
    }
  }

  async disconnectAll(): Promise<void> {
    await Promise.all([...this.sessions.keys()].map((id) => this.disconnect(id)))
  }

  async cancelAllQueries(sessionId: string): Promise<void> {
    const entries = [...this.activeQueries.entries()].filter(([, q]) => q.sessionId === sessionId)
    if (entries.length === 0) return
    const session = this.sessions.get(sessionId)
    if (!session) return
    let control: MysqlControlConnection | null = null
    try {
      control = await this.openControlConnection(session)
      for (const [queryId, active] of entries) {
        try {
          await control.query({
            sql: `KILL QUERY ${Number(active.threadId)}`,
            timeout: CONTROL_QUERY_TIMEOUT_MS,
          })
          const still = this.activeQueries.get(queryId)
          if (still && still.sessionId === sessionId) {
            still.cancelled = true
          }
        } catch {
          // best-effort per query
        }
      }
    } catch {
      // control connect failed — fall back to per-query path (still independent of business pool)
      for (const [queryId] of entries) {
        try {
          await this.cancelQuery(sessionId, queryId)
        } catch {}
      }
    } finally {
      if (control) {
        try {
          await control.end()
        } catch {}
      }
    }
  }

  async disconnectByConnectionId(connectionId: string): Promise<void> {
    const ids = [...this.sessions.values()]
      .filter((s) => s.connectionId === connectionId)
      .map((s) => s.id)
    for (const id of ids) {
      await this.disconnect(id)
    }
  }

  hasSession(sessionId: string): boolean {
    return this.sessions.has(sessionId)
  }

  getSession(sessionId: string): DbSessionInfo | null {
    const s = this.sessions.get(sessionId)
    return s ? this.toInfo(s) : null
  }

  listSessions(): DbSessionInfo[] {
    return [...this.sessions.values()].map((s) => this.toInfo(s))
  }

  async listDatabases(sessionId: string): Promise<string[]> {
    return mysqlBrowse.listDatabases(this.browseHost(), sessionId)
  }

  async listTables(sessionId: string, database?: string): Promise<string[]> {
    const infos = await this.listTableInfos(sessionId, database)
    return infos.map((t) => t.name)
  }

  async listTableInfos(sessionId: string, database?: string): Promise<DbTableInfo[]> {
    return mysqlBrowse.listTableInfos(this.browseHost(), sessionId, database)
  }

  async getTableColumns(sessionId: string, database: string, table: string): Promise<DbColumnInfo[]> {
    return mysqlBrowse.getTableColumns(this.browseHost(), sessionId, database, table)
  }

  async getTableIndexes(
    sessionId: string,
    database: string,
    table: string,
  ): Promise<DbIndexInfo[]> {
    return mysqlBrowse.getTableIndexes(this.browseHost(), sessionId, database, table)
  }

  async getCreateTable(sessionId: string, database: string, table: string): Promise<string> {
    return mysqlBrowse.getCreateTable(this.browseHost(), sessionId, database, table)
  }

  async browseTable(
    sessionId: string,
    database: string,
    table: string,
    page = 1,
    pageSize = 100,
    options?: DbBrowseOptions,
  ): Promise<DbTableBrowseResult> {
    return mysqlBrowse.browseTable(
      this.browseHost(),
      sessionId,
      database,
      table,
      page,
      pageSize,
      options,
    )
  }

  async useDatabase(sessionId: string, database: string): Promise<void> {
    const session = this.requireSession(sessionId)
    assertIdent(database)
    await session.pool.query(`USE ${quoteIdentMysql(database)}`)
    session.database = database
  }

  async createDatabase(
    sessionId: string,
    name: string,
    options?: { charset?: string; collate?: string },
  ): Promise<void> {
    const session = this.requireSession(sessionId)
    assertIdent(name)
    const parts = [`CREATE DATABASE ${quoteIdentMysql(name)}`]
    if (options?.charset && /^[A-Za-z0-9_]+$/.test(options.charset)) {
      parts.push(`CHARACTER SET ${options.charset}`)
    }
    if (options?.collate && /^[A-Za-z0-9_.]+$/.test(options.collate)) {
      parts.push(`COLLATE ${options.collate}`)
    }
    await session.pool.query(parts.join(' '))
  }

  async dropDatabase(sessionId: string, name: string): Promise<void> {
    const session = this.requireSession(sessionId)
    const control = await this.openControlConnection(session)
    try {
      const [rows] = await control.query('SELECT @@lower_case_table_names AS nameCase') as [RowDataPacket[], unknown]
      const caseInsensitive = Number(rows[0]?.nameCase) > 0
      const isTarget = (database?: string | null) => database === name
        || (caseInsensitive && database?.toLowerCase() === name.toLowerCase())
      const dropsPoolDefault = isTarget(session.poolOptions.database)
      // Replacing a pool with pinned or running work could interrupt that work.
      if (dropsPoolDefault && (
        [...this.pinnedClients.values()].some((pin) => pin.sessionId === sessionId) ||
        [...this.activeQueries.values()].some((query) => query.sessionId === sessionId)
      )) throw new Error(t('db.dropBusy'))
      if (this.sessions.get(sessionId) !== session) throw new Error(t('db.dropSessionChanged'))
      await control.query(`DROP DATABASE ${quoteIdentMysql(name)}`)
      if (this.sessions.get(sessionId) !== session) return
      if (isTarget(session.database)) session.database = null
      if (dropsPoolDefault) {
        const previousPool = session.pool
        session.poolOptions = { ...session.poolOptions, database: undefined }
        session.pool = mysql.createPool(session.poolOptions)
        void previousPool.end().catch(() => {})
      }
      this.countCache.invalidateSession(sessionId)
    } finally {
      await control.end().catch(() => {})
    }
  }

  async cancelQuery(sessionId: string, queryId: string): Promise<DbCancelResult> {
    if (typeof queryId !== 'string' || !queryId.trim()) {
      return { status: 'already_finished' }
    }
    const active = this.activeQueries.get(queryId)
    if (!active || active.sessionId !== sessionId) {
      return { status: 'already_finished' }
    }
    const session = this.sessions.get(sessionId)
    if (!session) {
      // No control plane; do not set cancelled / do not claim requested
      return { status: 'already_finished' }
    }
    let control: MysqlControlConnection | null = null
    try {
      // Independent of business pool saturation
      control = await this.openControlConnection(session)
      await control.query({
        sql: `KILL QUERY ${Number(active.threadId)}`,
        timeout: CONTROL_QUERY_TIMEOUT_MS,
      })
      // Race with natural finish: only mark cancelled if still active after server accepted
      const still = this.activeQueries.get(queryId)
      if (!still || still.sessionId !== sessionId) {
        return { status: 'already_finished' }
      }
      still.cancelled = true
      return { status: 'cancelled' }
    } catch (err: any) {
      const msg = String(err?.message || err || 'KILL QUERY failed')
      // Unknown thread id ≈ query already finished — do not pollute active.cancelled
      if (
        /Unknown thread id/i.test(msg)
        || err?.errno === 1094
        || err?.code === 'ER_NO_SUCH_THREAD'
      ) {
        return { status: 'already_finished' }
      }
      // failed: leave active.cancelled false so natural result is not rewritten as cancelled
      return { status: 'failed', error: sanitizeCancelError(msg) }
    } finally {
      if (control) {
        try {
          await control.end()
        } catch {}
      }
    }
  }

  async query(sessionId: string, sql: string, options?: DbQueryOptions): Promise<DbQueryResult> {
    const session = this.requireSession(sessionId)
    const trimmed = validateSqlInput(sql)
    const statements = splitExecutableSql(trimmed, 'mysql')
    const { maxRows, timeoutMs } = clampQueryLimits(options)
    const queryId =
      typeof options?.queryId === 'string' && options.queryId.trim()
        ? options.queryId.trim()
        : null
    const useDb =
      typeof options?.database === 'string' && options.database.trim()
        ? options.database.trim()
        : null
    const clientKey =
      typeof options?.clientKey === 'string' && options.clientKey.trim()
        ? options.clientKey.trim()
        : null

    const pin =
      clientKey ? this.pinnedClients.get(this.pinKey(sessionId, clientKey)) : undefined
    const usePinned = !!(pin && pin.inTransaction)
    const conn = usePinned ? pin!.conn : await session.pool.getConnection()
    const start = Date.now()
    /** When false, connection was destroyed (not released) — must not release again. */
    let connectionReusable = true
    let endedInTx = usePinned
    try {
      if (queryId) {
        const [idRows] = await conn.query<RowDataPacket[]>('SELECT CONNECTION_ID() AS id')
        const threadId = Number(idRows[0]?.id)
        this.activeQueries.set(queryId, { sessionId, threadId, cancelled: false })
      }

      if (useDb) {
        assertIdent(useDb)
        await conn.query(`USE ${quoteIdentMysql(useDb)}`)
        if (usePinned) pin!.database = useDb
      }

      const allowStream = statements.length === 1 && !usePinned
      const executeOne = async (stmt: string): Promise<DbQueryResult> => {
        if (queryId && this.activeQueries.get(queryId)?.cancelled) {
          throw cancelledError()
        }
        const elapsed = Date.now() - start
        if (elapsed >= timeoutMs) {
          throw Object.assign(new Error('Query timed out'), {
            errno: 3024,
            code: 'ER_QUERY_TIMEOUT',
          })
        }
        const remaining = Math.max(1, timeoutMs - elapsed)
        try {
          const executed = await this.executeOnConn(conn, stmt, {
            maxRows,
            timeoutMs: remaining,
            start,
            queryId,
            allowStream,
          })
          if (!executed.connectionReusable) connectionReusable = false
          return executed.result
        } catch (streamErr: any) {
          if (streamErr?.connectionReusable === false) {
            connectionReusable = false
          }
          throw streamErr
        }
      }

      let result: DbQueryResult
      if (statements.length <= 1) {
        const stmt = statements[0] || trimmed
        result = await executeOne(stmt)
        endedInTx = applyTxCommand(endedInTx, classifyTxStatement(stmt, 'mysql'))
      } else {
        const batch = await runSqlBatch({
          statements,
          dialect: 'mysql',
          startedInTransaction: usePinned,
          executeOne,
          rollback: async () => {
            await conn.query('ROLLBACK')
          },
        })
        result = batch.result
        endedInTx = batch.inTransaction
      }

      if (!connectionReusable) endedInTx = false

      result = {
        ...result,
        transaction: { inTransaction: endedInTx, autocommit: !endedInTx },
      }

      if (connectionReusable) {
        await this.settleQueryConnection({
          sessionId,
          clientKey,
          conn,
          usePinned,
          endedInTx,
          database: useDb || (usePinned ? pin!.database : session.database),
        })
      }

      return result
    } catch (err: any) {
      if (queryId && this.activeQueries.get(queryId)?.cancelled) {
        throw cancelledError()
      }
      if (err?.errno === 1317 || err?.code === 'ER_QUERY_INTERRUPTED') {
        throw cancelledError()
      }
      const holding =
        !!clientKey
        && this.pinnedClients.get(this.pinKey(sessionId, clientKey))?.conn === conn
      if (!holding && connectionReusable) {
        try {
          await conn.query('ROLLBACK')
        } catch {}
      }
      throw err
    } finally {
      if (queryId) this.activeQueries.delete(queryId)
      const hold =
        connectionReusable
        && !!clientKey
        && this.pinnedClients.get(this.pinKey(sessionId, clientKey))?.conn === conn
      if (connectionReusable && !hold) {
        try {
          conn.release()
        } catch {}
      } else if (!connectionReusable && usePinned && clientKey) {
        this.pinnedClients.delete(this.pinKey(sessionId, clientKey))
      }
    }
  }

  /**
   * After a successful query, pin leftover SQL transactions or release a pin
   * closed by COMMIT/ROLLBACK in the script.
   */
  private async settleQueryConnection(opts: {
    sessionId: string
    clientKey: string | null
    conn: mysql.PoolConnection
    usePinned: boolean
    endedInTx: boolean
    database: string | null
  }): Promise<void> {
    const { sessionId, clientKey, conn, usePinned, endedInTx, database } = opts
    if (endedInTx) {
      if (clientKey) {
        const existing = this.pinnedClients.get(this.pinKey(sessionId, clientKey))
        if (existing?.conn === conn) {
          existing.inTransaction = true
          existing.database = database
          return
        }
        this.pinnedClients.set(this.pinKey(sessionId, clientKey), {
          sessionId,
          clientKey,
          conn,
          inTransaction: true,
          database,
        })
        return
      }
      try {
        await conn.query('ROLLBACK')
      } catch {}
      return
    }
    if (usePinned && clientKey) {
      this.pinnedClients.delete(this.pinKey(sessionId, clientKey))
      try {
        await conn.query('SET autocommit = 1')
      } catch {}
    }
  }

  private async executeOnConn(
    conn: mysql.PoolConnection,
    sql: string,
    opts: {
      maxRows: number
      timeoutMs: number
      start: number
      queryId: string | null
      allowStream: boolean
    },
  ): Promise<{ result: DbQueryResult; connectionReusable: boolean }> {
    const { maxRows, timeoutMs, start, queryId, allowStream } = opts
    const plan = planSqlRowLimit(sql, maxRows, 'mysql')
    if (plan.mode === 'unsupported') {
      throw new Error(plan.error)
    }

    if (plan.mode === 'stream' && allowStream) {
      return this.queryStreamCapped(conn, sql, maxRows, timeoutMs, start, queryId)
    }

    const sqlToRun = plan.mode === 'rewrite' ? plan.sql : sql
    const [result, fields] = await conn.query({
      sql: sqlToRun,
      timeout: timeoutMs,
    })

    if (queryId && this.activeQueries.get(queryId)?.cancelled) {
      throw cancelledError()
    }

    const durationMs = Date.now() - start

    if (Array.isArray(result) && fields && Array.isArray(fields)) {
      const rows = result as RowDataPacket[]
      const fieldList = fields as FieldPacket[]
      const columns = fieldList.map((f) => f.name)
      const allowTruncate = plan.mode === 'rewrite' || plan.mode === 'stream'
      const truncated = allowTruncate && rows.length > maxRows
      const sliced = truncated ? rows.slice(0, maxRows) : rows
      const mapped = sliced.map((row) => {
        const out: Record<string, unknown> = {}
        for (const col of columns) {
          out[col] = serializeCell((row as any)[col])
        }
        return out
      })
      return {
        connectionReusable: true,
        result: {
          columns,
          rows: mapped,
          rowCount: mapped.length,
          truncated,
          durationMs,
          hasResultSet: true,
        },
      }
    }

    const header = result as ResultSetHeader
    return {
      connectionReusable: true,
      result: {
        columns: [],
        rows: [],
        rowCount: 0,
        truncated: false,
        affectedRows: header.affectedRows,
        insertId: header.insertId,
        durationMs,
        hasResultSet: false,
      },
    }
  }

  /**
   * Full-table export stream (DB-012). Independent of UI maxRows; uses raw stream.
   */
  async exportTableStream(
    sessionId: string,
    database: string,
    table: string,
    options: {
      browse?: DbBrowseOptions
      maxRows: number
      format: DbExportFormat
    } & DbExportStreamHandlers,
  ): Promise<{ columns: string[]; rowsWritten: number; truncated: boolean }> {
    const session = this.requireSession(sessionId)
    assertIdent(database)
    assertIdent(table)
    const dumpColumns = options.mysqlDumpColumns
    const maxRows = dumpColumns ? Number.POSITIVE_INFINITY : Math.min(Math.max(options.maxRows || 1_000_000, 1), 5_000_000)
    const where = buildWhereClauseMysql(options.browse)
    let orderSql = ''
    if (options.browse?.orderBy) {
      assertIdent(options.browse.orderBy)
      orderSql = ` ORDER BY ${quoteIdentMysql(options.browse.orderBy)} ${
        options.browse.orderDir === 'desc' ? 'DESC' : 'ASC'
      }`
    }
    const projection = dumpColumns ? dumpColumns.map(quoteIdentMysql).join(', ') || '1' : '*'
    const sql =
      `SELECT ${projection} FROM ${quoteIdentMysql(database)}.${quoteIdentMysql(table)}`
      + (where.clause || '')
      + orderSql

    const conn = await session.pool.getConnection()
    /** false → destroy physical conn (stream.destroy does not stop COM_QUERY). */
    let connectionReusable = true
    let columns: string[] = []
    let rowsWritten = 0
    let truncated = false
    let cancelPoll: ReturnType<typeof setInterval> | null = null
    let previousTimeZone: string | undefined

    try {
      if (dumpColumns) {
        const [rows] = await conn.query<RowDataPacket[]>('SELECT @@SESSION.time_zone AS timeZone')
        previousTimeZone = String(rows[0].timeZone)
        await conn.query('SET SESSION time_zone = ?', ['+00:00'])
      }
      await new Promise<void>((resolve, reject) => {
        const raw = (conn as any).connection
        if (!raw || typeof raw.query !== 'function') {
          reject(new Error('MySQL streaming requires raw connection'))
          return
        }
        const queryCmd = dumpColumns ? raw.query({
          sql, values: where.params, dateStrings: true, rowsAsArray: true,
          typeCast: (field: { type: string; string: (encoding: string) => string | null; buffer: () => Buffer | null }, next: () => unknown) => {
            if (field.type === 'JSON') return field.string('utf8')
            if (field.type === 'GEOMETRY') return field.buffer()
            return next()
          },
        }) : where.params.length
          ? raw.query(sql, where.params)
          : raw.query(sql)
        if (!queryCmd || typeof queryCmd.stream !== 'function') {
          reject(new Error('MySQL driver does not support query streaming'))
          return
        }
        const stream = queryCmd.stream({ highWaterMark: 64, objectMode: true })
        let settled = false
        let rowPending = false
        let streamEnded = false
        const finish = (fn: () => void) => {
          if (settled) return
          settled = true
          if (cancelPoll) {
            clearInterval(cancelPoll)
            cancelPoll = null
          }
          try {
            stream.destroy()
          } catch {}
          fn()
        }

        const abortExport = (err: Error) => {
          connectionReusable = false
          // Kill protocol consumer: destroy pool connection immediately
          try {
            ;(conn as any).destroy?.()
          } catch {}
          finish(() => reject(err))
        }

        // Poll cancel even when stream is paused waiting on onRow
        cancelPoll = setInterval(() => {
          if (settled) return
          if (options.isCancelled()) {
            abortExport(
              Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' }),
            )
          }
        }, 50)
        if (typeof cancelPoll === 'object' && cancelPoll && 'unref' in cancelPoll) {
          ;(cancelPoll as NodeJS.Timeout).unref?.()
        }

        stream.on('fields', (fields: FieldPacket[]) => {
          columns = (fields || []).map((f) => f.name)
          void options.onColumns?.(columns)
        })

        stream.on('data', (row: RowDataPacket) => {
          if (options.isCancelled()) {
            abortExport(
              Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' }),
            )
            return
          }
          if (rowsWritten >= maxRows) {
            truncated = true
            connectionReusable = false
            try {
              ;(conn as any).destroy?.()
            } catch {}
            finish(() => resolve())
            return
          }
          if (!columns.length) columns = Object.keys(row)
          const out: Record<string, unknown> = Object.create(null)
          if (dumpColumns) dumpColumns.forEach((col, i) => { out[col] = row[i] })
          else for (const col of columns) out[col] = serializeCell(row[col], { column: col })
          rowsWritten++
          const maybe = options.onRow(out, columns)
          if (maybe && typeof (maybe as Promise<void>).then === 'function') {
            rowPending = true
            stream.pause()
            void Promise.resolve(maybe)
              .then(() => {
                rowPending = false
                if (settled) return
                if (options.isCancelled()) {
                  abortExport(
                    Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' }),
                  )
                } else if (streamEnded) {
                  finish(resolve)
                } else {
                  stream.resume()
                }
              })
              .catch((err) => {
                abortExport(err instanceof Error ? err : new Error(String(err)))
              })
          }
        })

        stream.on('error', (err: Error) => {
          // destroy() after cancel may surface as error — map if already cancelling
          if (options.isCancelled() || (err as any)?.code === 'EXPORT_CANCELLED') {
            abortExport(
              Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' }),
            )
            return
          }
          connectionReusable = false
          finish(() => reject(err))
        })

        stream.on('end', () => {
          streamEnded = true
          if (!rowPending) finish(resolve)
        })
      })

      return { columns, rowsWritten, truncated }
    } finally {
      if (cancelPoll) {
        clearInterval(cancelPoll)
        cancelPoll = null
      }
      if (connectionReusable) {
        try {
          if (previousTimeZone !== undefined) await conn.query('SET SESSION time_zone = ?', [previousTimeZone])
          conn.release()
        } catch { conn.destroy() }
      } else {
        try {
          ;(conn as any).destroy?.()
        } catch {
          try {
            conn.release()
          } catch {}
        }
      }
    }
  }

  private queryStreamCapped(
    conn: mysql.PoolConnection,
    sql: string,
    maxRows: number,
    timeoutMs: number,
    start: number,
    queryId: string | null,
  ): Promise<{ result: DbQueryResult; connectionReusable: boolean }> {
    return runMysqlQueryStreamCapped(
      conn, sql, maxRows, timeoutMs, start,
      () => !!queryId && this.activeQueries.get(queryId)?.cancelled === true,
    )
  }

  private requireSession(sessionId: string): LiveSession {
    const s = this.sessions.get(sessionId)
    if (!s) throw new Error('Database session not found')
    return s
  }

  private toInfo(s: LiveSession): DbSessionInfo {
    return {
      sessionId: s.id,
      connectionId: s.connectionId,
      profileUpdatedAt: s.profileUpdatedAt,
      connectionName: s.connectionName,
      engine: 'mysql',
      host: s.host,
      port: s.port,
      username: s.username,
      database: s.database,
      serverVersion: s.serverVersion,
    }
  }
}
