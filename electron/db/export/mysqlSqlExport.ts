import { quoteIdentMysql } from '../common'

export const MYSQL_DUMP_HEADER = `-- LiteConnect MySQL table structure and data
-- Select the destination database before running this script.
SET @liteconnect_fk = @@SESSION.FOREIGN_KEY_CHECKS;
SET @liteconnect_tz = @@SESSION.time_zone;
SET @liteconnect_sql_mode = @@SESSION.sql_mode;
SET @liteconnect_client = @@SESSION.character_set_client;
SET @liteconnect_results = @@SESSION.character_set_results;
SET @liteconnect_collation = @@SESSION.collation_connection;
SET NAMES utf8mb4;
SET SESSION FOREIGN_KEY_CHECKS = 0;
SET SESSION time_zone = '+00:00';
SET SESSION sql_mode = 'NO_AUTO_VALUE_ON_ZERO';
`

export const MYSQL_DUMP_FOOTER = `
SET SESSION sql_mode = @liteconnect_sql_mode;
SET SESSION time_zone = @liteconnect_tz;
SET SESSION FOREIGN_KEY_CHECKS = @liteconnect_fk;
SET SESSION character_set_client = @liteconnect_client;
SET SESSION character_set_results = @liteconnect_results;
SET SESSION collation_connection = @liteconnect_collation;
`

function hexLiteral(value: Buffer): string {
  return `X'${value.toString('hex')}'`
}

function mysqlLiteral(value: unknown): string {
  if (value === null) return 'NULL'
  if (typeof value === 'number' && Number.isFinite(value) || typeof value === 'bigint') return String(value)
  if (Buffer.isBuffer(value)) return hexLiteral(value)
  if (typeof value !== 'string') throw new Error('Unexpected MySQL export value')
  if (/[\\\p{Cc}]/u.test(value)) return `CONVERT(${hexLiteral(Buffer.from(value))} USING utf8mb4)`
  return `'${value.replace(/'/g, "''")}'`
}

export function mysqlInsertWriter(table: string, columns: string[]) {
  const prefix = columns.length
    ? `INSERT INTO ${quoteIdentMysql(table)} (${columns.map(quoteIdentMysql).join(', ')}) VALUES `
    : `INSERT INTO ${quoteIdentMysql(table)} () VALUES `
  return (row: Record<string, unknown>) => `${prefix}(${columns.map(name => mysqlLiteral(row[name])).join(', ')});\n`
}
