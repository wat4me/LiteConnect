import type { DirectoryApprovalRule, DirectoryApprovalStore } from '../../shared/mcp/directoryApprovals'
import { COLLECTIONS, getAppDatabase } from './appDatabase'

const COLLECTION = COLLECTIONS.directoryApprovals

export const directoryApprovalStore: DirectoryApprovalStore = {
  list: () => getAppDatabase().getCollection<DirectoryApprovalRule>(COLLECTION),
  has: id => getAppDatabase().getDocument<DirectoryApprovalRule>(COLLECTION, id)?.id === id,
  save: rule => {
    const database = getAppDatabase()
    database.transaction(() => {
      if (!database.getDocument(COLLECTION, rule.id)) database.setDocument(COLLECTION, rule.id, rule, -rule.createdAt)
    })
  },
  revoke: id => getAppDatabase().deleteDocument(COLLECTION, id),
}
