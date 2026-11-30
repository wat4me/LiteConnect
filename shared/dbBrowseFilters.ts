import type { DbFilterOp } from './types/database'

export const DB_MAX_COLUMN_FILTERS = 32

export const DB_COLUMN_FILTER_OPS = [
  'eq', 'ne', 'like', 'gt', 'gte', 'lt', 'lte', 'is_null', 'is_not_null',
] as const satisfies readonly DbFilterOp[]

export function columnFilterNeedsValue(op: DbFilterOp): boolean {
  return op !== 'is_null' && op !== 'is_not_null'
}
