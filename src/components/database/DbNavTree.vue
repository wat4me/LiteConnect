<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import AppIcon from '../icons/AppIcon.vue'
import InlineLabel from '../common/InlineLabel.vue'
import type { DbConnection, DbTableInfo } from '../../env.d'
import { formatRows } from '@/domain/database/dbFormat'
import { MYSQL_SYSTEM_DATABASES } from '@shared/dbDropTarget'

const { t, locale } = useI18n()

const props = defineProps<{
  connections: DbConnection[]
  loading: boolean
  /** Prefer isConnecting; connectingId kept for single-flag callers */
  connectingId?: string | null
  isConnecting?: (id: string) => boolean
  selectedTableKey: string
  isTreeLoading: (key: string) => boolean
  isConnActive: (id: string) => boolean
  isConnFocused: (id: string) => boolean
  isConnExpanded: (id: string) => boolean
  isDbExpanded: (connectionId: string, database: string) => boolean
  hasExpandedDatabases: boolean
  databasesOf: (connectionId: string) => string[]
  tablesFor: (connectionId: string, db: string) => DbTableInfo[]
  treeDbKey: (connectionId: string, database: string) => string
}>()

function connConnecting(id: string): boolean {
  if (props.isConnecting) return props.isConnecting(id)
  return props.connectingId === id
}

const emit = defineEmits<{
  create: []
  toggleConnection: [conn: DbConnection]
  connect: [conn: DbConnection]
  disconnect: [connectionId: string]
  edit: [conn: DbConnection]
  remove: [conn: DbConnection]
  export: []
  import: []
  expandDatabase: [connectionId: string, db: string]
  reloadTables: [connectionId: string, db: string]
  collapseDatabases: []
  tableClick: [connectionId: string, database: string, table: DbTableInfo]
  connContext: [e: MouseEvent, conn: DbConnection]
  dbContext: [e: MouseEvent, connectionId: string, database: string]
  tableContext: [e: MouseEvent, connectionId: string, database: string, table: DbTableInfo]
}>()

const navFilter = ref('')
type NavScope = 'all' | 'online' | 'current'
const navScope = ref<NavScope>('all')
const collapsedGroups = ref(new Set<string>())
const focusedConnection = computed(() => props.connections.find((conn) =>
  props.isConnActive(conn.id) && props.isConnFocused(conn.id),
))
const onlineCount = computed(() => props.connections.filter((conn) => props.isConnActive(conn.id)).length)
const scope = computed<NavScope>(() => navScope.value === 'current' && !focusedConnection.value ? 'all' : navScope.value)
const visibleConnections = computed(() => {
  if (scope.value === 'current') return focusedConnection.value ? [focusedConnection.value] : []
  if (scope.value === 'online') {
    return props.connections.filter((conn) => props.isConnActive(conn.id) || connConnecting(conn.id))
  }
  return props.connections
})
const showSystemDbs = ref(localStorage.getItem('LiteConnect.db.showSystemDbs') === 'true')
watch(showSystemDbs, (val) => {
  localStorage.setItem('LiteConnect.db.showSystemDbs', String(val))
})

const filteredConnections = computed(() => {
  const q = navFilter.value.trim().toLowerCase()
  if (!q) return visibleConnections.value
  return visibleConnections.value.filter((c) => {
    if (
      c.name.toLowerCase().includes(q) ||
      c.host.toLowerCase().includes(q) ||
      c.username.toLowerCase().includes(q) ||
      (c.database || '').toLowerCase().includes(q) ||
      (c.group || '').toLowerCase().includes(q)
    ) {
      return true
    }
    if (props.isConnActive(c.id)) {
      return filteredDbs(c.id).length > 0
    }
    return false
  })
})

function toggleGroup(name: string) {
  if (!collapsedGroups.value.delete(name)) collapsedGroups.value.add(name)
}

watch(() => focusedConnection.value?.id, () => {
  const conn = focusedConnection.value
  if (conn) collapsedGroups.value.delete(conn.group?.trim() || '')
})

/** Group connections for display; empty group last */
const groupedConnections = computed(() => {
  const list = filteredConnections.value
  const map = new Map<string, DbConnection[]>()
  for (const c of list) {
    const g = c.group?.trim() || ''
    if (!map.has(g)) map.set(g, [])
    map.get(g)!.push(c)
  }
  const keys = [...map.keys()].sort((a, b) => {
    if (!a) return 1
    if (!b) return -1
    return a.localeCompare(b, locale.value)
  })
  return keys.map((name) => ({ name, items: map.get(name)! }))
})

function filteredDbs(connectionId: string): string[] {
  let list = props.databasesOf(connectionId)
  if (!showSystemDbs.value) {
    list = list.filter((db) => !MYSQL_SYSTEM_DATABASES.includes(db.toLowerCase()))
  }
  const q = navFilter.value.trim().toLowerCase()
  if (!q) return list
  return list.filter((db) => {
    if (db.toLowerCase().includes(q)) return true
    return props.tablesFor(connectionId, db).some((t) => t.name.toLowerCase().includes(q))
  })
}

/** 筛选时：库名已匹配则展示全部表；否则只展示匹配的表 */
function visibleTables(connectionId: string, db: string): DbTableInfo[] {
  const all = props.tablesFor(connectionId, db)
  const q = navFilter.value.trim().toLowerCase()
  if (!q || db.toLowerCase().includes(q)) return all
  return all.filter((t) => t.name.toLowerCase().includes(q))
}

const hasNavFilter = computed(() => !!navFilter.value.trim())
const showGroupLabels = computed(() =>
  scope.value !== 'current' && groupedConnections.value.some((group) => !!group.name),
)

function groupExpanded(name: string): boolean {
  return !showGroupLabels.value || hasNavFilter.value || !collapsedGroups.value.has(name)
}

/** While searching, force-open matching branches so table hits are visible. */
function connExpandedForDisplay(connectionId: string): boolean {
  if (props.isConnExpanded(connectionId)) return true
  if (!hasNavFilter.value || !props.isConnActive(connectionId)) return false
  return filteredDbs(connectionId).length > 0
}

function dbExpandedForDisplay(connectionId: string, db: string): boolean {
  if (props.isDbExpanded(connectionId, db)) return true
  if (!hasNavFilter.value) return false
  // Show table list when filter hits this db or any table under it
  const q = navFilter.value.trim().toLowerCase()
  if (db.toLowerCase().includes(q)) return true
  return props.tablesFor(connectionId, db).some((t) => t.name.toLowerCase().includes(q))
}
</script>

<template>
  <aside class="bk-sidebar">
    <div class="bk-sidebar-head">
      <span>{{ t('database.nav.title') }}</span>
      <div class="nav-head-actions">
        <button
          type="button"
          class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm nav-head-btn"
          :title="t('database.nav.collapseDatabases')"
          :aria-label="t('database.nav.collapseDatabases')"
          :disabled="!hasExpandedDatabases || hasNavFilter"
          @click="emit('collapseDatabases')"
        >
          <AppIcon name="list-collapse" size="sm" />
        </button>
        <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm nav-head-btn" :title="t('database.nav.import')" :aria-label="t('database.nav.import')" @click="emit('import')">
          <AppIcon name="download" size="sm" />
        </button>
        <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm nav-head-btn" :title="t('database.nav.export')" :aria-label="t('database.nav.export')" @click="emit('export')">
          <AppIcon name="upload" size="sm" />
        </button>
        <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm nav-head-btn" :title="t('database.nav.create')" :aria-label="t('database.nav.create')" @click="emit('create')">
          <AppIcon name="plus" size="sm" />
        </button>
      </div>
    </div>
    <div class="bk-sidebar-search">
      <input v-model="navFilter" class="ui-input ui-input-sm" :placeholder="t('database.nav.filterPlaceholder')" :aria-label="t('database.nav.filterPlaceholder')" />
      <button
        type="button"
        class="ui-icon-btn ui-icon-btn-ghost system-db-toggle"
        :class="{ active: showSystemDbs }"
        :aria-pressed="showSystemDbs"
        :aria-label="showSystemDbs ? t('database.nav.hideSystemDbs') : t('database.nav.showSystemDbs')"
        :title="showSystemDbs ? t('database.nav.hideSystemDbs') : t('database.nav.showSystemDbs')"
        @click="showSystemDbs = !showSystemDbs"
      >
        <AppIcon :name="showSystemDbs ? 'eye' : 'eye-off'" size="sm" />
      </button>
    </div>
    <div v-if="connections.length" class="nav-scopes" role="group" :aria-label="t('database.nav.scopeLabel')">
      <button type="button" class="nav-scope" :aria-pressed="scope === 'all'" @click="navScope = 'all'">
        {{ t('database.nav.scopeAll') }}
      </button>
      <button type="button" class="nav-scope" :aria-pressed="scope === 'online'" @click="navScope = 'online'">
        {{ t('database.nav.scopeOnline') }} <span class="nav-scope-count">{{ onlineCount }}</span>
      </button>
      <button
        type="button"
        class="nav-scope"
        :aria-pressed="scope === 'current'"
        :disabled="!focusedConnection"
        @click="navScope = 'current'"
      >{{ t('database.nav.scopeCurrent') }}</button>
    </div>
    <div class="bk-sidebar-scroll">
      <div v-if="loading" class="nav-muted">{{ t('database.nav.loading') }}</div>
      <div v-else-if="filteredConnections.length === 0" class="nav-empty">
        <p v-if="scope === 'online' && visibleConnections.length === 0">{{ t('database.nav.noOnline') }}</p>
        <p v-else-if="hasNavFilter">{{ t('database.nav.noMatch') }}</p>
        <p v-else>{{ t('database.nav.empty') }}</p>
        <button v-if="scope !== 'all'" type="button" class="ui-btn ui-btn-ghost ui-btn-sm" @click="navScope = 'all'">
          {{ t('database.nav.showAll') }}
        </button>
      </div>

      <template v-for="group in groupedConnections" :key="group.name">
        <button
          v-if="showGroupLabels"
          type="button"
          class="nav-group-label"
          :disabled="hasNavFilter"
          :aria-expanded="groupExpanded(group.name)"
          @click="toggleGroup(group.name)"
        >
          <AppIcon class="bk-chevron" :class="{ open: groupExpanded(group.name) }" name="chevron-right" size="xs" aria-hidden="true" />
          <span class="nav-group-name" :title="group.name">{{ group.name || t('database.nav.ungrouped') }}</span>
          <span class="nav-group-count">{{ group.items.length }}</span>
        </button>
        <div v-for="conn in groupExpanded(group.name) ? group.items : []" :key="conn.id" class="nav-conn-block">
        <div
          class="nav-conn-row"
          :class="{
            focused: isConnFocused(conn.id),
          }"
          @click="emit('toggleConnection', conn)"
          @dblclick="emit('connect', conn)"
          @contextmenu="emit('connContext', $event, conn)"
        >
          <button
            type="button"
            class="nav-conn-main"
            :aria-current="isConnFocused(conn.id) ? 'true' : undefined"
            :aria-expanded="connExpandedForDisplay(conn.id)"
            :aria-busy="connConnecting(conn.id)"
          >
            <AppIcon
              class="bk-chevron"
              :class="{ open: connExpandedForDisplay(conn.id) }"
              name="chevron-right"
              size="xs"
              aria-hidden="true"
            />
            <AppIcon class="nav-conn-icon" name="server" size="sm" aria-hidden="true" />
            <span
              class="nav-conn-name"
              :title="`${conn.host}:${conn.port}${conn.sshConnectionId ? t('database.nav.sshTunnelSuffix') : ''}`"
            >
              {{ conn.name }}
            </span>
            <span
              v-if="isConnActive(conn.id)"
              class="nav-live-dot"
              role="img"
              :aria-label="t('database.nav.connected')"
              :title="t('database.nav.connected')"
            ></span>
            <span
              v-else-if="connConnecting(conn.id)"
              class="bk-spinner"
              :title="t('database.nav.connecting')"
            ></span>
            <span v-if="conn.sshConnectionId" class="nav-tunnel-badge" :title="t('database.nav.sshTunnel')">SSH</span>
          </button>
          <div class="nav-conn-actions" @click.stop @dblclick.stop>
            <button type="button" class="ui-icon-btn ui-icon-btn-sm" :title="t('database.nav.edit')" :aria-label="t('database.nav.edit')" @click="emit('edit', conn)">
              <AppIcon name="edit" size="xs" />
            </button>
            <button type="button" :title="t('database.nav.delete')" :aria-label="t('database.nav.delete')" class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-danger danger" @click="emit('remove', conn)">
              <AppIcon name="delete" size="xs" />
            </button>
          </div>
          <button
            v-if="isConnActive(conn.id)"
            type="button"
            class="ui-icon-btn ui-icon-btn-sm nav-conn-disconnect"
            :title="t('database.nav.disconnect', { name: conn.name })"
            :aria-label="t('database.nav.disconnect', { name: conn.name })"
            @click.stop="emit('disconnect', conn.id)"
            @dblclick.stop
          >
            <AppIcon name="unplug" size="sm" />
          </button>
        </div>

        <div v-if="connExpandedForDisplay(conn.id) && isConnActive(conn.id)" class="nav-conn-children">
          <div v-if="databasesOf(conn.id).length === 0" class="nav-muted indent">{{ t('database.nav.noDatabases') }}</div>
          <div
            v-for="db in filteredDbs(conn.id)"
            :key="conn.id + ':' + db"
            class="bk-db-block"
            :class="{ expanded: dbExpandedForDisplay(conn.id, db) }"
          >
            <button
              type="button"
              class="bk-db-row"
              :aria-expanded="dbExpandedForDisplay(conn.id, db)"
              @click="emit('expandDatabase', conn.id, db)"
              @contextmenu="emit('dbContext', $event, conn.id, db)"
            >
              <AppIcon
                class="bk-chevron"
                :class="{ open: dbExpandedForDisplay(conn.id, db) }"
                name="chevron-right"
                size="xs"
              />
              <AppIcon name="database" size="sm" class="bk-ico db" />
              <InlineLabel :text="db" />
              <span v-if="conn.defaultQueryDatabase === db" class="bk-db-default">{{ t('database.nav.defaultQueryDatabase') }}</span>
              <span
                v-if="isTreeLoading(treeDbKey(conn.id, db))"
                class="bk-spinner"
                :title="t('database.nav.loading')"
              ></span>
            </button>
            <div v-if="dbExpandedForDisplay(conn.id, db)" class="bk-table-list">
              <button
                v-for="t in visibleTables(conn.id, db)"
                :key="t.name"
                type="button"
                class="bk-table-row"
                :class="{ selected: selectedTableKey === conn.id + '.' + db + '.' + t.name }"
                :aria-current="selectedTableKey === conn.id + '.' + db + '.' + t.name ? 'true' : undefined"
                :title="t.comment || t.name"
                @click="emit('tableClick', conn.id, db, t)"
                @dblclick="emit('tableClick', conn.id, db, t)"
                @contextmenu="emit('tableContext', $event, conn.id, db, t)"
              >
                <AppIcon
                  v-if="t.type === 'view'"
                  name="view"
                  size="sm"
                  class="bk-ico view"
                />
                <AppIcon
                  v-else
                  name="table"
                  size="sm"
                  class="bk-ico table"
                />
                <InlineLabel :text="t.name" :title="t.comment || t.name">
                  <span v-if="t.rows != null" class="bk-rowcount">{{ formatRows(t.rows) }}</span>
                </InlineLabel>
              </button>
              <div
                v-if="visibleTables(conn.id, db).length === 0 && !isTreeLoading(treeDbKey(conn.id, db))"
                class="bk-tree-empty"
              >
                {{ t('database.nav.noTables') }}
              </div>
              <button type="button" class="ui-btn ui-btn-ghost ui-btn-xs bk-reload-tables" @click="emit('reloadTables', conn.id, db)">
                {{ t('database.nav.reloadTables') }}
              </button>
            </div>
          </div>
        </div>
        <div v-else-if="isConnExpanded(conn.id) && connConnecting(conn.id)" class="nav-muted indent">
          {{ t('database.nav.connecting') }}
        </div>
      </div>
      </template>
    </div>
  </aside>
</template>

<style scoped>
.bk-sidebar {
  width: clamp(200px, 21cqw, 264px);
  min-width: 200px;
  border-right: 1px solid var(--border-color);
  background: var(--bg-secondary);
  display: flex;
  flex-direction: column;
}

.nav-head-actions {
  display: flex;
  align-items: center;
  gap: 2px;
}

.nav-group-label {
  display: flex;
  align-items: center;
  gap: 5px;
  width: 100%;
  padding: 6px;
  margin-top: 2px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--font-caption);
  font-weight: 650;
  text-align: start;
  cursor: pointer;
}

.nav-group-label:hover:not(:disabled) {
  background: var(--tab-hover-surface);
}

.nav-group-label:disabled {
  cursor: default;
}

.nav-group-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.nav-group-count,
.nav-scope-count {
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}

.nav-scopes {
  display: flex;
  gap: 2px;
  margin: 0 8px 5px;
  padding: 2px;
  border-radius: var(--radius-sm);
  background: var(--segment-track);
}

.nav-scope {
  flex: 1 1 0;
  min-width: 0;
  min-height: var(--icon-btn-sm);
  padding: 2px 3px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--font-ui-sm);
  white-space: nowrap;
  cursor: pointer;
}

.nav-scope:hover:not(:disabled) {
  color: var(--text-primary);
}

.nav-scope[aria-pressed='true'] {
  background: var(--segment-selected);
  box-shadow: var(--segment-selected-shadow);
  color: var(--text-primary);
  font-weight: 650;
}

.nav-scope:disabled {
  opacity: 0.45;
  cursor: default;
}

.nav-tunnel-badge {
  flex-shrink: 0;
  font-size: 9px;
  font-weight: 700;
  padding: 0 4px;
  border-radius: 3px;
  background: color-mix(in srgb, var(--accent) 18%, transparent);
  color: var(--accent);
  vertical-align: middle;
  white-space: nowrap;
}

.bk-sidebar-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 8px 6px 12px;
  font-size: var(--font-ui);
  font-weight: 650;
  color: var(--text-primary);
  border-bottom: 1px solid var(--border-color);
}

.bk-sidebar-scroll {
  flex: 1;
  overflow: auto;
  border-top: 1px solid var(--border-color);
  padding: 4px 6px;
}

.nav-muted {
  padding: 10px 12px;
  font-size: var(--font-ui-sm);
  color: var(--text-secondary);
}

.nav-muted.indent {
  padding-left: 28px;
}

.nav-empty {
  padding: 20px 12px;
  text-align: center;
  color: var(--text-secondary);
  font-size: var(--font-ui-sm);
}

.nav-empty p {
  margin: 0 0 10px;
}

.nav-conn-block {
  margin-bottom: 1px;
}

.nav-conn-row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 2px;
  padding-inline-end: 3px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  user-select: none;
}

.nav-conn-row:hover {
  background: var(--tab-hover-surface);
}

.nav-conn-row.focused {
  background: var(--accent-bg);
}

.nav-conn-row.focused::before {
  content: "";
  position: absolute;
  inset-inline-start: 0;
  inset-block: 7px;
  width: 2px;
  border-radius: 2px;
  background: var(--accent);
  pointer-events: none;
}

.nav-conn-main {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 0;
  min-height: calc(30px * var(--ui-scale));
  padding: 4px 2px 4px 7px;
  border: 0;
  border-radius: inherit;
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  font-size: var(--font-ui-sm);
  text-align: start;
  cursor: pointer;
}

.nav-conn-main:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

.nav-conn-icon {
  flex-shrink: 0;
  color: var(--text-secondary);
}

.nav-conn-name {
  min-width: 0;
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  line-height: 1.3;
}

.nav-conn-row.focused .nav-conn-name {
  font-weight: 650;
}

.nav-live-dot {
  width: 6px;
  height: 6px;
  flex-shrink: 0;
  border-radius: 50%;
  background: var(--success);
}

.nav-conn-actions {
  display: flex;
  align-items: center;
  gap: 1px;
  flex-shrink: 0;
  width: 46px;
  justify-content: flex-end;
  opacity: 0;
  pointer-events: none;
  transition: opacity 0.12s;
}

.nav-conn-row:hover .nav-conn-actions,
.nav-conn-row:focus-within .nav-conn-actions {
  opacity: 1;
  pointer-events: auto;
}

/* Compact size so row actions fit inside the dense tree row height. */
.nav-conn-actions button {
  width: 22px;
  height: 22px;
}

.nav-conn-disconnect {
  flex-shrink: 0;
  width: 24px;
  height: 24px;
}

.nav-conn-children {
  padding-inline-start: 8px;
}

.bk-db-block {
  position: relative;
}

.bk-db-block.expanded > .bk-db-row {
  position: sticky;
  top: 0;
  z-index: 4;
  background: var(--bg-secondary);
}

.bk-db-row,
.bk-table-row {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 6px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-primary);
  text-align: left;
  padding: 5px 10px;
  font-size: var(--font-ui-sm);
  cursor: pointer;
}

.bk-db-row:hover,
.bk-table-row:hover {
  background: var(--tab-hover-surface);
}

.bk-db-default {
  margin-inline-start: auto;
  flex-shrink: 0;
  color: var(--text-secondary);
  font-size: var(--font-caption);
}

.bk-db-block.expanded > .bk-db-row:hover {
  background: color-mix(in srgb, var(--text-primary) 5%, var(--bg-secondary));
}

.bk-table-row.selected {
  background: var(--accent-bg);
}

.bk-chevron {
  font-size: var(--font-ui-sm);
  color: var(--text-secondary);
  transition: transform 0.12s;
  flex-shrink: 0;
}

.bk-chevron.open {
  transform: rotate(90deg);
}

.bk-ico {
  flex-shrink: 0;
  color: var(--text-secondary);
}

.bk-ico.table {
  color: #63b3ed;
}

.bk-ico.view {
  color: #f6ad55;
}

.bk-rowcount {
  font-size: var(--font-caption);
  color: var(--text-secondary);
}

.bk-table-list {
  padding-bottom: 4px;
}

.bk-table-row {
  padding-left: 28px;
}

.bk-tree-empty {
  padding: 2px 10px 4px 28px;
  font-size: var(--font-caption);
  color: var(--text-secondary);
}

.bk-reload-tables {
  display: flex;
  width: calc(100% - 22px);
  margin: 2px 0 2px 22px;
  justify-content: flex-start;
}

.bk-spinner {
  width: 12px;
  height: 12px;
  flex-shrink: 0;
  box-sizing: border-box;
  border: 1.5px solid color-mix(in srgb, var(--accent) 28%, transparent);
  border-top-color: var(--accent);
  border-radius: 50%;
  animation: db-spin 0.7s linear infinite;
}

@keyframes db-spin {
  to {
    transform: rotate(360deg);
  }
}

.bk-sidebar-search {
  padding: 8px 8px 5px;
  display: flex;
  gap: 6px;
  align-items: center;
}

.bk-sidebar-search input {
  flex: 1;
  min-width: 0;
}
</style>
