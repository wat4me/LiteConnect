import { v4 as uuidv4 } from 'uuid'
import { COLLECTIONS, getAppDatabase } from './appDatabase'
import { decryptStoredSecret, encryptStoredSecret, secretEncryptionAvailable } from './storedSecrets'
import { t } from '../i18n'
import { LEGACY_DEFAULT_GROUP_NAME } from '../../shared/i18n/legacy'
import { buildGroupTree } from '../../shared/groupTree'
import {
  mapImportedSshConnection,
  sanitizeDynamicForwards,
  sanitizeRemoteForwards,
  stripSecretsFromExport,
} from './connectionTransfer'
import type { Connection, Group, SavedCredential } from '../../shared/types/connection'

export type { Connection, Group, SavedCredential }
type KnowledgeProfile = Pick<Connection, 'id' | 'name' | 'host' | 'port' | 'username'>

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export class CredentialStore {
  private connections: Connection[] = []
  private knowledgeDirectory?: { source: Connection[]; length: number; profiles: Map<string, KnowledgeProfile> }
  private knowledgeRevision = 0
  private groups: Group[] = []
  private savedCredentials: SavedCredential[] = []
  private initialized = false
  private initPromise: Promise<void> | null = null
  private decryptedCache: Map<string, { value: string; ts: number }> = new Map()
  private decryptedCacheGeneration = 0
  private readonly CACHE_TTL_MS = 5 * 60 * 1000

  async init(): Promise<void> {
    if (this.initialized) return
    if (!this.initPromise) {
      this.initPromise = this.load().then(() => {
        this.initialized = true
      }).catch(error => {
        this.initPromise = null
        throw error
      })
    }
    await this.initPromise
  }

  private async decrypt(value: string, encrypted?: boolean): Promise<string> {
    if (encrypted) return decryptStoredSecret(value, 'crypto.passwordDecryptFailed', 'password')
    return value
  }

  private async decryptOrEmpty(value: string, encrypted?: boolean): Promise<string> {
    try {
      return await this.decrypt(value, encrypted)
    } catch {
      return ''
    }
  }

  private async decryptPrivateKey(value: string, encrypted?: boolean): Promise<string> {
    if (encrypted) return decryptStoredSecret(value, 'crypto.privateKeyDecryptFailed', 'privateKey')
    return value
  }

  private async decryptPrivateKeyOrUndefined(value: string, encrypted?: boolean): Promise<string | undefined> {
    if (!value) return undefined
    try {
      return await this.decryptPrivateKey(value, encrypted)
    } catch {
      return undefined
    }
  }

  private async load(): Promise<void> {
    const database = getAppDatabase()
    this.connections = database.getCollection<Connection>(COLLECTIONS.sshConnections)
    this.groups = database.getCollection<Group>(COLLECTIONS.sshGroups)
    this.savedCredentials = database.getCollection<SavedCredential>(COLLECTIONS.savedCredentials)

    const tree = buildGroupTree(this.groups)
    let repairedParents = false
    for (const group of this.groups) {
      const parentId = tree.getParentId(group.id)
      if ((group.parentId ?? null) !== parentId) {
        group.parentId = parentId
        repairedParents = true
      }
    }
    if (repairedParents) await this.saveGroups()

    await this.migrateGroupField()
    // Always keep a real default group; migrate legacy "ungrouped" connections into it.
    await this.ensureDefaultGroupAndReassign()
    if ((this.needsPasswordMigration() || this.needsPrivateKeyMigration() || this.needsSavedCredentialMigration())
      && await secretEncryptionAvailable()) {
      if (this.needsPasswordMigration()) {
        await this.migratePasswords()
      }
      if (this.needsPrivateKeyMigration()) {
        await this.migratePrivateKeys()
      }
      if (this.needsSavedCredentialMigration()) {
        await this.migrateSavedCredentials()
      }
    }
  }

  /** Return the default group id (creates one if needed). */
  getDefaultGroupId(): string {
    const def = this.groups.find((g) => g.isDefault)
    if (def) return def.id
    const sorted = [...this.groups].sort((a, b) => a.order - b.order)
    if (sorted[0]) return sorted[0].id
    // Synchronous fallback should not happen after ensureDefaultGroupAndReassign
    return ''
  }

  /**
   * Ensure there is exactly one isDefault group named for new installs,
   * and every connection belongs to an existing group (no virtual "ungrouped").
   */
  private async ensureDefaultGroupAndReassign(): Promise<void> {
    let dirtyGroups = false
    let dirtyConns = false

    if (this.groups.length === 0) {
      this.groups.push({
        id: uuidv4(),
        name: t('sharedText.defaultGroup'),
        order: 0,
        isDefault: true,
      })
      dirtyGroups = true
    } else {
      const defaults = this.groups.filter((g) => g.isDefault)
      if (defaults.length === 0) {
        // Prefer a group already named 默认分组, else first by order
        const named = this.groups.find((g) => g.name === LEGACY_DEFAULT_GROUP_NAME || g.name === t('sharedText.defaultGroup'))
        const target =
          named || [...this.groups].sort((a, b) => a.order - b.order)[0]
        for (const g of this.groups) g.isDefault = g.id === target.id
        dirtyGroups = true
      } else if (defaults.length > 1) {
        // Keep the first as sole default
        let kept = false
        for (const g of this.groups) {
          if (g.isDefault) {
            if (!kept) kept = true
            else {
              g.isDefault = false
              dirtyGroups = true
            }
          }
        }
      }
    }

    const groupIds = new Set(this.groups.map((g) => g.id))
    const fallback = this.groups.find((g) => g.isDefault)?.id || this.groups[0].id
    for (const conn of this.connections) {
      if (!conn.group || !groupIds.has(conn.group)) {
        conn.group = fallback
        dirtyConns = true
      }
    }

    if (dirtyGroups) await this.saveGroups()
    if (dirtyConns) await this.saveConnections()
  }

  private needsSavedCredentialMigration(): boolean {
    return this.savedCredentials.some(c => c.password && !c.encrypted)
  }

  private async migrateSavedCredentials(): Promise<void> {
    let migrated = false
    for (const credential of this.savedCredentials) {
      if (!credential.encrypted && credential.password) {
        credential.password = await encryptStoredSecret(credential.password)
        credential.encrypted = true
        migrated = true
      }
    }
    if (migrated) {
      await this.saveSavedCredentials()
    }
  }

  private needsPasswordMigration(): boolean {
    return this.connections.some(c => c.password && !c.encrypted)
  }

  private async migratePasswords(): Promise<void> {
    let migrated = false
    for (const conn of this.connections) {
      if (!conn.encrypted && conn.password) {
        conn.password = await encryptStoredSecret(conn.password)
        conn.encrypted = true
        migrated = true
      }
    }
    if (migrated) {
      await this.saveConnections()
    }
  }

  private needsPrivateKeyMigration(): boolean {
    return this.connections.some(c => c.privateKey && !c.privateKeyEncrypted)
  }

  private async migratePrivateKeys(): Promise<void> {
    let migrated = false
    for (const conn of this.connections) {
      if (!conn.privateKeyEncrypted && conn.privateKey) {
        conn.privateKey = await encryptStoredSecret(conn.privateKey)
        conn.privateKeyEncrypted = true
        migrated = true
      }
    }
    if (migrated) {
      await this.saveConnections()
    }
  }

  private async migrateGroupField() {
    let migrated = false
    const nameToId: Record<string, string> = {}

    for (const g of this.groups) {
      nameToId[g.name] = g.id
    }

    for (const conn of this.connections) {
      if (conn.group && !UUID_RE.test(conn.group)) {
        let groupId = nameToId[conn.group]
        if (!groupId) {
          const newGroup: Group = {
            id: uuidv4(),
            name: conn.group,
            order: this.groups.length,
            isDefault: false,
          }
          this.groups.push(newGroup)
          nameToId[conn.group] = newGroup.id
          groupId = newGroup.id
        }
        conn.group = groupId
        migrated = true
      }
    }

    if (migrated) {
      await Promise.all([this.saveConnections(), this.saveGroups()])
    }
  }

  private async saveConnections(): Promise<void> {
    this.knowledgeDirectory = undefined
    this.knowledgeRevision++
    getAppDatabase().replaceCollection(
      COLLECTIONS.sshConnections,
      this.connections,
      (connection) => connection.id,
    )
  }

  private async saveGroups(): Promise<void> {
    getAppDatabase().replaceCollection(COLLECTIONS.sshGroups, this.groups, (group) => group.id)
  }

  private async saveSavedCredentials(): Promise<void> {
    getAppDatabase().replaceCollection(
      COLLECTIONS.savedCredentials,
      this.savedCredentials,
      (credential) => credential.id,
    )
  }

  /** List/UI payload: never include secret material. */
  private toPublic(conn: Connection): Connection {
    return {
      ...conn,
      password: '',
      privateKey: undefined,
      jumpPassword: undefined,
      jumpPrivateKey: undefined,
      encrypted: undefined,
      privateKeyEncrypted: undefined,
      jumpPasswordEncrypted: undefined,
      jumpPrivateKeyEncrypted: undefined,
      hasPrivateKey: !!conn.privateKey,
      hasJumpPassword: !!conn.jumpPassword,
      hasJumpPrivateKey: !!conn.jumpPrivateKey,
    }
  }

  private stripPassword(conn: Connection): Connection {
    return this.toPublic(conn)
  }

  private stripSavedCredentialPassword(credential: SavedCredential): SavedCredential {
    return { ...credential, password: '' }
  }

  getConnections(): Connection[] {
    return this.connections
      .map(conn => this.stripPassword(conn))
      .sort((a, b) => {
        const ap = a.pinned === true ? 1 : 0
        const bp = b.pinned === true ? 1 : 0
        if (ap !== bp) return bp - ap
        const ao = typeof a.order === 'number' ? a.order : Number.MAX_SAFE_INTEGER
        const bo = typeof b.order === 'number' ? b.order : Number.MAX_SAFE_INTEGER
        if (ao !== bo) return ao - bo
        return (a.createdAt || 0) - (b.createdAt || 0)
      })
  }

  /** Identity-only lookup: avoids cloning/sorting every connection during knowledge tool calls. */
  private knowledgeProfiles(): Map<string, KnowledgeProfile> {
    if (!this.knowledgeDirectory || this.knowledgeDirectory.source !== this.connections || this.knowledgeDirectory.length !== this.connections.length) {
      this.knowledgeDirectory = { source: this.connections, length: this.connections.length, profiles: new Map(this.connections.map(profile => [profile.id,
        { id: profile.id, name: profile.name, host: profile.host, port: profile.port, username: profile.username }])) }
      this.knowledgeRevision++
    }
    return this.knowledgeDirectory.profiles
  }
  getKnowledgeProfiles(): KnowledgeProfile[] { return [...this.knowledgeProfiles().values()].map(profile => ({ ...profile })) }
  getKnowledgeProfile(id: string): KnowledgeProfile | undefined {
    const profile = this.knowledgeProfiles().get(id)
    return profile ? { ...profile } : undefined
  }
  getKnowledgeProfileRevision(): number { this.knowledgeProfiles(); return this.knowledgeRevision }

  /** Toggle pin; returns updated connection (password stripped). */
  async setConnectionPinned(id: string, pinned: boolean): Promise<Connection> {
    const idx = this.connections.findIndex((c) => c.id === id)
    if (idx === -1) throw new Error('Connection not found')
    this.connections[idx] = {
      ...this.connections[idx],
      pinned: pinned ? true : undefined,
      updatedAt: Date.now(),
    }
    await this.saveConnections()
    return this.stripPassword(this.connections[idx])
  }

  /** Bump useCount + lastConnectedAt after a successful connect. */
  async recordConnectionUsage(id: string): Promise<Connection | null> {
    const idx = this.connections.findIndex((c) => c.id === id)
    if (idx === -1) return null
    const prev = this.connections[idx]
    const useCount = (typeof prev.useCount === 'number' && prev.useCount > 0 ? prev.useCount : 0) + 1
    this.connections[idx] = {
      ...prev,
      useCount,
      lastConnectedAt: Date.now(),
      updatedAt: Date.now(),
    }
    await this.saveConnections()
    return this.stripPassword(this.connections[idx])
  }

  async getConnectionsForExport(includeSecrets = false): Promise<Connection[]> {
    return Promise.all(this.connections.map(async (conn) => {
      const base = {
        ...this.toPublic(conn),
        hasPrivateKey: undefined,
        hasJumpPassword: undefined,
        hasJumpPrivateKey: undefined,
      }
      if (!includeSecrets) {
        return stripSecretsFromExport({
          ...base,
          password: '',
        }) as Connection
      }
      return {
        ...base,
        password: await this.decryptCachedOrEmpty(conn.id),
        privateKey: conn.privateKey
          ? await this.decryptPrivateKeyOrUndefined(conn.privateKey, conn.privateKeyEncrypted)
          : undefined,
        jumpPassword: conn.jumpPassword
          ? await this.decryptOrEmpty(conn.jumpPassword, conn.jumpPasswordEncrypted)
          : undefined,
        jumpPrivateKey: conn.jumpPrivateKey
          ? await this.decryptPrivateKeyOrUndefined(conn.jumpPrivateKey, conn.jumpPrivateKeyEncrypted)
          : undefined,
        encrypted: false,
        privateKeyEncrypted: false,
        jumpPasswordEncrypted: false,
        jumpPrivateKeyEncrypted: false,
      }
    }))
  }

  async getConnectionSecrets(id: string): Promise<{
    password: string
    privateKey: string
    jumpPassword: string
    jumpPrivateKey: string
  }> {
    const empty = { password: '', privateKey: '', jumpPassword: '', jumpPrivateKey: '' }
    const conn = this.connections.find((c) => c.id === id)
    if (!conn) return empty
    return {
      password: await this.decryptCachedOrEmpty(id),
      privateKey: conn.privateKey
        ? await this.decryptPrivateKeyOrUndefined(conn.privateKey, conn.privateKeyEncrypted) || ''
        : '',
      jumpPassword: conn.jumpPassword
        ? await this.decryptOrEmpty(conn.jumpPassword, conn.jumpPasswordEncrypted)
        : '',
      jumpPrivateKey: conn.jumpPrivateKey
        ? await this.decryptPrivateKeyOrUndefined(conn.jumpPrivateKey, conn.jumpPrivateKeyEncrypted) || ''
        : '',
    }
  }

  async importConnections(list: unknown[], importedGroups?: unknown): Promise<{ imported: number; skipped: number; total: number }> {
    let imported = 0
    let skipped = 0
    const existing = this.getConnections()
    const groupIds = new Map<string, string>()
    const matchedGroups = new Set<string>()
    if (Array.isArray(importedGroups)) {
      const validGroups = importedGroups.filter((raw): raw is Group =>
        !!raw && typeof raw === 'object' && typeof raw.id === 'string' && !!raw.id
        && typeof raw.name === 'string' && !!raw.name.trim(),
      ).map((raw, index) => ({ ...raw, name: raw.name.trim(),
        order: Number.isFinite(raw.order) ? raw.order : index }))
      const tree = buildGroupTree(validGroups)
      for (const { group } of tree.rows) {
        const importedParent = tree.getParentId(group.id)
        const parentId = importedParent ? groupIds.get(importedParent)! : null
        const match = this.groups.find(local => !matchedGroups.has(local.id) && local.name === group.name
          && (local.parentId ?? null) === parentId)
        const saved = match || await this.saveGroup({ name: group.name, parentId })
        groupIds.set(group.id, saved.id)
        matchedGroups.add(saved.id)
      }
    }
    for (const raw of list) {
      const mapped = mapImportedSshConnection(raw)
      if (!mapped) {
        skipped++
        continue
      }
      if (mapped.group && groupIds.has(mapped.group)) mapped.group = groupIds.get(mapped.group)
      const dup = existing.find(
        (c) => c.host === mapped.host && c.username === mapped.username && c.port === (mapped.port || 22),
      )
      if (dup) {
        skipped++
        continue
      }
      try {
        const saved = await this.saveConnection(mapped)
        existing.push(saved)
        imported++
      } catch {
        skipped++
      }
    }
    return { imported, skipped, total: list.length }
  }

  getConnection(id: string): Connection | undefined {
    const conn = this.connections.find((c) => c.id === id)
    if (!conn) return undefined
    return this.stripPassword(conn)
  }

  async getConnectionForAuth(id: string): Promise<Connection | undefined> {
    const conn = this.connections.find((c) => c.id === id)
    if (!conn) return undefined
    const password = await this.decryptCached(conn.id)
    const privateKey = conn.privateKey
      ? await this.decryptPrivateKey(conn.privateKey, conn.privateKeyEncrypted)
      : undefined
    const jumpPassword = conn.jumpPassword
      ? await this.decryptOrEmpty(conn.jumpPassword, conn.jumpPasswordEncrypted)
      : undefined
    const jumpPrivateKey = conn.jumpPrivateKey
      ? await this.decryptPrivateKey(conn.jumpPrivateKey, conn.jumpPrivateKeyEncrypted)
      : undefined
    return {
      ...conn,
      password,
      privateKey,
      jumpPassword,
      jumpPrivateKey,
    }
  }

  async getConnectionPassword(id: string): Promise<string | undefined> {
    const conn = this.connections.find((c) => c.id === id)
    if (!conn) return undefined
    return this.decryptCachedOrEmpty(id)
  }

  clearDecryptedCache(): void {
    this.decryptedCacheGeneration++
    this.decryptedCache.clear()
  }

  private async decryptCached(connectionId: string): Promise<string> {
    const conn = this.connections.find((c) => c.id === connectionId)
    if (!conn) return ''
    const entry = this.decryptedCache.get(connectionId)
    if (entry && Date.now() - entry.ts < this.CACHE_TTL_MS) {
      return entry.value
    }
    if (entry) {
      this.decryptedCache.delete(connectionId)
    }
    const generation = this.decryptedCacheGeneration
    const decrypted = await this.decrypt(conn.password, conn.encrypted)
    if (generation === this.decryptedCacheGeneration && this.connections.some(current => current === conn)) {
      this.decryptedCache.set(connectionId, { value: decrypted, ts: Date.now() })
    }
    return decrypted
  }

  private async decryptCachedOrEmpty(connectionId: string): Promise<string> {
    try {
      return await this.decryptCached(connectionId)
    } catch {
      return ''
    }
  }

  async saveConnection(conn: Partial<Connection> & { name: string; host: string; username: string; password: string }): Promise<Connection> {
    const now = Date.now()
    const cacheGeneration = this.decryptedCacheGeneration
    let saved: Connection

    const [password, privateKey, jumpPassword, jumpPrivateKey] = await Promise.all([
      encryptStoredSecret(conn.password),
      conn.privateKey ? encryptStoredSecret(conn.privateKey) : conn.privateKey,
      conn.jumpHost && conn.jumpPassword ? encryptStoredSecret(conn.jumpPassword) : conn.jumpPassword,
      conn.jumpHost && conn.jumpPrivateKey ? encryptStoredSecret(conn.jumpPrivateKey) : conn.jumpPrivateKey,
    ])
    const passwordSealed =
      conn.password
        ? { password, encrypted: true as const }
        : conn.id
          ? {}
          : { password: '', encrypted: false as const }

    const applyOptionalSecret = (
      next: Connection,
      incoming: string | undefined,
      valueKey: 'privateKey' | 'jumpPassword' | 'jumpPrivateKey',
      flagKey: 'privateKeyEncrypted' | 'jumpPasswordEncrypted' | 'jumpPrivateKeyEncrypted',
    ): Connection => {
      if (incoming === undefined) return next
      if (!incoming) {
        return { ...next, [valueKey]: undefined, [flagKey]: false }
      }
      return { ...next, [valueKey]: incoming, [flagKey]: true }
    }

    const {
      privateKey: _pk,
      jumpPassword: _jp,
      jumpPrivateKey: _jpk,
      password: _pw,
      encrypted: _enc,
      privateKeyEncrypted: _pke,
      jumpPasswordEncrypted: _jpe,
      jumpPrivateKeyEncrypted: _jpke,
      hasPrivateKey: _hpk,
      hasJumpPassword: _hjp,
      hasJumpPrivateKey: _hjpk,
      ...connPublic
    } = conn

    const encryptedConn = {
      ...connPublic,
      ...passwordSealed,
      useAgent: !!conn.useAgent,
      localForwards: Array.isArray(conn.localForwards)
        ? conn.localForwards
            .filter((f: any) => f && f.localPort > 0 && f.remoteHost && f.remotePort > 0)
            .map((f: any) => ({
              localPort: Number(f.localPort),
              remoteHost: String(f.remoteHost),
              remotePort: Number(f.remotePort),
            }))
        : undefined,
      remoteForwards: sanitizeRemoteForwards(conn.remoteForwards),
      dynamicForwards: sanitizeDynamicForwards(conn.dynamicForwards),
    }

    // Jump secrets: undefined = keep; '' = clear; value = replace. No jumpHost → wipe.
    const applyJumpSecrets = (base: Connection): Connection => {
      let next = { ...base }
      if (!conn.jumpHost) {
        next.jumpPassword = undefined
        next.jumpPasswordEncrypted = false
        next.jumpPrivateKey = undefined
        next.jumpPrivateKeyEncrypted = false
        next.jumpHost = undefined
        next.jumpPort = undefined
        next.jumpUsername = undefined
        return next
      }
      next = applyOptionalSecret(next, jumpPassword, 'jumpPassword', 'jumpPasswordEncrypted')
      next = applyOptionalSecret(next, jumpPrivateKey, 'jumpPrivateKey', 'jumpPrivateKeyEncrypted')
      return next
    }

    const groupIds = new Set(this.groups.map((g) => g.id))
    const resolvedGroup =
      encryptedConn.group && groupIds.has(encryptedConn.group as string)
        ? (encryptedConn.group as string)
        : this.getDefaultGroupId()

    if (conn.id) {
      const idx = this.connections.findIndex((c) => c.id === conn.id)
      if (idx === -1) {
        throw new Error('Connection not found')
      }
      this.connections[idx] = applyOptionalSecret(
        applyJumpSecrets({
          ...this.connections[idx],
          ...encryptedConn,
          group: resolvedGroup,
          updatedAt: now,
        } as Connection),
        privateKey,
        'privateKey',
        'privateKeyEncrypted',
      )
      saved = this.connections[idx]
    } else {
      const maxOrder = this.connections.reduce(
        (max, c) => Math.max(max, typeof c.order === 'number' ? c.order : -1),
        -1,
      )
      saved = applyOptionalSecret(
        applyJumpSecrets({
          ...encryptedConn,
          id: uuidv4(),
          port: conn.port || 22,
          order: maxOrder + 1,
          group: resolvedGroup,
          createdAt: now,
          updatedAt: now,
        } as Connection),
        privateKey,
        'privateKey',
        'privateKeyEncrypted',
      )
      this.connections.push(saved)
    }

    if (conn.password) this.decryptedCache.delete(saved.id)
    await this.saveConnections()
    if (conn.password && cacheGeneration === this.decryptedCacheGeneration && this.connections.includes(saved)) {
      this.decryptedCache.set(saved.id, { value: conn.password, ts: Date.now() })
    }
    return this.toPublic(saved)
  }

  async updateConnectionGroup(id: string, groupId: string | undefined): Promise<Connection> {
    const idx = this.connections.findIndex((c) => c.id === id)
    if (idx === -1) throw new Error('Connection not found')
    const groupIds = new Set(this.groups.map((g) => g.id))
    // null/empty/orphan → default group (no virtual ungrouped bucket)
    const resolved =
      groupId && groupIds.has(groupId) ? groupId : this.getDefaultGroupId()
    this.connections[idx] = { ...this.connections[idx], group: resolved, updatedAt: Date.now() }
    await this.saveConnections()
    return this.stripPassword(this.connections[idx])
  }

  /**
   * Reorder connections. `orderedIds` may be a partial list (e.g. only the current group);
   * those ids keep their relative slots in the master array but appear in the new order.
   */
  async reorderConnections(orderedIds: string[]): Promise<void> {
    if (!Array.isArray(orderedIds) || orderedIds.length === 0) return
    const idSet = new Set(orderedIds)
    const subset = orderedIds
      .map((id) => this.connections.find((c) => c.id === id))
      .filter((c): c is Connection => !!c)
    if (subset.length === 0) return

    let subsetIdx = 0
    const result: Connection[] = []
    for (const conn of this.connections) {
      if (idSet.has(conn.id)) {
        const next = subset[subsetIdx++]
        if (next) result.push(next)
      } else {
        result.push(conn)
      }
    }
    // Safety: append any leftover from subset (should not happen)
    while (subsetIdx < subset.length) {
      result.push(subset[subsetIdx++])
    }

    this.connections = result.map((conn, index) => ({
      ...conn,
      order: index,
    }))
    await this.saveConnections()
  }

  getSavedCredentials(): SavedCredential[] {
    return this.savedCredentials
      .map(credential => this.stripSavedCredentialPassword(credential))
      .sort((a, b) => b.updatedAt - a.updatedAt)
  }

  async getSavedCredentialPassword(id: string): Promise<string | undefined> {
    const credential = this.savedCredentials.find((c) => c.id === id)
    if (!credential) return undefined
    return this.decryptOrEmpty(credential.password, credential.encrypted)
  }

  async saveSavedCredential(credential: Partial<SavedCredential> & { name: string; username: string; password: string }): Promise<SavedCredential> {
    const now = Date.now()
    const encryptedCredential = {
      ...credential,
      password: await encryptStoredSecret(credential.password),
      encrypted: true,
    }
    let saved: SavedCredential

    if (credential.id) {
      const idx = this.savedCredentials.findIndex((c) => c.id === credential.id)
      if (idx === -1) {
        throw new Error('Saved credential not found')
      }
      this.savedCredentials[idx] = {
        ...this.savedCredentials[idx],
        ...encryptedCredential,
        updatedAt: now,
      } as SavedCredential
      saved = this.savedCredentials[idx]
    } else {
      saved = {
        ...encryptedCredential,
        id: uuidv4(),
        createdAt: now,
        updatedAt: now,
      } as SavedCredential
      this.savedCredentials.push(saved)
    }

    await this.saveSavedCredentials()
    return {
      ...saved,
      password: '',
    }
  }

  async deleteSavedCredential(id: string): Promise<boolean> {
    const idx = this.savedCredentials.findIndex((c) => c.id === id)
    if (idx === -1) return false
    this.savedCredentials.splice(idx, 1)
    await this.saveSavedCredentials()
    return true
  }

  async deleteConnection(id: string): Promise<boolean> {
    const idx = this.connections.findIndex((c) => c.id === id)
    if (idx === -1) return false
    this.connections.splice(idx, 1)
    this.decryptedCache.delete(id)
    await this.saveConnections()
    return true
  }

  getGroups(): Group[] {
    return buildGroupTree(this.groups).rows.map(({ group }) => ({ ...group }))
  }

  async saveGroup(group: Partial<Group> & { name: string }): Promise<Group> {
    const existing = group.id ? this.groups.find(item => item.id === group.id) : undefined
    if (group.id && !existing) throw new Error('Group not found')
    if (typeof group.name !== 'string' || !group.name.trim()) throw new Error('Invalid group name')
    const parentId = group.parentId === undefined ? existing?.parentId ?? null : group.parentId
    if (parentId !== null && (typeof parentId !== 'string' || !this.groups.some(item => item.id === parentId))) {
      throw new Error('Group parent not found')
    }
    if (group.id && parentId && buildGroupTree(this.groups).getSubtreeIds(group.id).has(parentId)) {
      throw new Error('Cannot move a group into itself or its descendants')
    }
    group = { ...group, name: group.name.trim(), parentId }
    let saved: Group

    if (group.id) {
      const idx = this.groups.findIndex((g) => g.id === group.id)
      if (idx === -1) {
        throw new Error('Group not found')
      }
      this.groups[idx] = {
        ...this.groups[idx],
        ...group,
      } as Group
      saved = this.groups[idx]
    } else {
      const maxOrder = this.groups.reduce((max, g) => Math.max(max, g.order), -1)
      saved = {
        id: uuidv4(),
        name: group.name,
        order: group.order ?? maxOrder + 1,
        isDefault: group.isDefault ?? false,
        parentId,
      }
      this.groups.push(saved)
    }

    if (saved.isDefault) {
      for (const item of this.groups) item.isDefault = item.id === saved.id
    }
    await this.saveGroups()
    return saved
  }

  async deleteGroup(id: string): Promise<boolean> {
    const idx = this.groups.findIndex((g) => g.id === id)
    if (idx === -1) return false
    const wasDefault = this.groups[idx].isDefault
    const parentId = this.groups[idx].parentId ?? null
    this.groups.splice(idx, 1)
    // Removing a container preserves its children and their connections.
    for (const group of this.groups) {
      if (group.parentId === id) group.parentId = parentId
    }

    // Always keep at least one real group
    if (this.groups.length === 0) {
      this.groups.push({
        id: uuidv4(),
        name: t('sharedText.defaultGroup'),
        order: 0,
        isDefault: true,
      })
    } else if (wasDefault || !this.groups.some((g) => g.isDefault)) {
      const next = [...this.groups].sort((a, b) => a.order - b.order)[0]
      for (const g of this.groups) g.isDefault = g.id === next.id
    }

    const fallback = this.groups.find((g) => g.isDefault)?.id || this.groups[0].id
    for (const conn of this.connections) {
      if (conn.group === id || !conn.group) {
        conn.group = fallback
      }
    }

    await this.saveGroups()
    await this.saveConnections()
    return true
  }

  async reorderGroups(orderedIds: string[]): Promise<void> {
    const idSet = new Set(this.groups.map((g) => g.id))
    let order = 0
    for (const id of new Set(orderedIds)) {
      if (idSet.has(id)) {
        const g = this.groups.find((g) => g.id === id)
        if (g) g.order = order++
      }
    }
    for (const g of this.groups) {
      if (!orderedIds.includes(g.id)) {
        g.order = order++
      }
    }
    await this.saveGroups()
  }

  async setDefaultGroup(id: string | null): Promise<void> {
    // Always keep exactly one default group (cannot clear all).
    if (!id || !this.groups.some((g) => g.id === id)) {
      await this.ensureDefaultGroupAndReassign()
      return
    }
    for (const g of this.groups) {
      g.isDefault = g.id === id
    }
    await this.saveGroups()
  }
}
