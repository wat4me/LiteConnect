import type { DbDropTarget, DbEngine, DbTableInfo } from './types/database'

export const MYSQL_SYSTEM_DATABASES = ['information_schema', 'mysql', 'performance_schema', 'sys']

export function tableDropTarget(engine: DbEngine, database: string, table: DbTableInfo): DbDropTarget | null {
  if (table.type !== 'table') return null
  if (engine !== 'mysql' && !table.identity) return null
  return { kind: 'table', database, table: table.identity?.name ?? table.name, schema: table.identity?.schema }
}

export function isProtectedDropTarget(engine: DbEngine, target: DbDropTarget): boolean {
  const database = target.database.toLowerCase()
  if (engine === 'mysql') return MYSQL_SYSTEM_DATABASES.includes(database)
  if (engine === 'oracle') {
    return target.kind === 'database' || database === 'sys' || database === 'system'
  }
  if (target.kind === 'database') return ['postgres', 'template0', 'template1'].includes(database)
  const schema = target.schema?.toLowerCase()
  return schema === 'information_schema' || !!schema?.startsWith('pg_')
}
