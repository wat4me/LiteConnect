/** Public preview of a standing mkdir rule. The main process owns the host-key binding. */
export type DirectoryApprovalScope = {
  connectionName: string
  host: string
  port: number
  username: string
  parent: string
}

export type DirectoryApprovalRule = DirectoryApprovalScope & { id: string; createdAt: number }

export interface DirectoryApprovalStore {
  list(): DirectoryApprovalRule[]
  has(id: string): boolean
  save(rule: DirectoryApprovalRule): void
  revoke(id: string): void
}
