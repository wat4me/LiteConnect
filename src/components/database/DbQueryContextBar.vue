<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { createTxDurationTimer } from '@/utils/database/txDurationTimer'
import AppIcon from '../icons/AppIcon.vue'
import type { SavedQuery } from '@/domain/database/types'
import { truncateHistorySql } from '@/utils/database/queryHistoryLog'
import { useOutsideDismiss } from '@/composables/shared/useOutsideDismiss'

const { t } = useI18n()

const props = defineProps<{
  connectionName: string
  connectionMeta: string
  database: string
  databases: string[]
  sessionAlive: boolean
  loading: boolean
  inTransaction: boolean
  transactionStartedAt?: number | null
  readOnly: boolean
  savedQueries: SavedQuery[]
}>()

const emit = defineEmits<{
  changeDatabase: [database: string]
  beginTx: []
  commitTx: []
  rollbackTx: []
  'update:readOnly': [value: boolean]
  deleteSavedQuery: [id: string]
  renameSavedQuery: [id: string, newTitle: string]
  applySavedQuery: [item: SavedQuery]
}>()

const showDbPicker = ref(false)
const dbPickerFilter = ref('')
const dbPickerSearchRef = ref<HTMLInputElement | null>(null)
const dbPickerWrapRef = ref<HTMLElement | null>(null)
const dbPickerButton = ref<HTMLButtonElement | null>(null)
const savedPickerWrapRef = ref<HTMLElement | null>(null)
const savedPickerButton = ref<HTMLButtonElement | null>(null)
const durationText = ref('0:00')
const timer = createTxDurationTimer({
  onTick: (ms) => {
    durationText.value = timer.format(ms)
  },
})

const filteredPickerDbs = computed(() => {
  const q = dbPickerFilter.value.trim().toLowerCase()
  if (!q) return props.databases
  return props.databases.filter((d) => d.toLowerCase().includes(q))
})

const dbSwitchDisabled = computed(
  () => props.loading || !props.sessionAlive || props.inTransaction,
)

const dbSwitchTitle = computed(() => {
  if (props.inTransaction) return t('database.tx.switchDbDisabledTitle')
  return t('database.query.pickDatabaseTitle')
})

const commitModeLabel = computed(() =>
  props.inTransaction ? t('database.tx.inTransaction') : t('database.tx.autocommit'),
)

const showSavedPicker = ref(false)

useOutsideDismiss(
  showDbPicker,
  (escapeEvent) => {
    showDbPicker.value = false
    if (escapeEvent) dbPickerButton.value?.focus()
  },
  () => [dbPickerWrapRef.value],
)

useOutsideDismiss(
  showSavedPicker,
  (escapeEvent) => {
    showSavedPicker.value = false
    if (escapeEvent) savedPickerButton.value?.focus()
  },
  () => [savedPickerWrapRef.value],
)

onBeforeUnmount(() => {
  timer.stop()
})

function syncTimer() {
  if (props.inTransaction && props.transactionStartedAt != null) {
    timer.start(props.transactionStartedAt)
    durationText.value = timer.format(timer.elapsedMs())
  } else {
    timer.stop()
    durationText.value = '0:00'
  }
}

watch(
  () => [props.inTransaction, props.transactionStartedAt] as const,
  () => syncTimer(),
  { immediate: true },
)

async function openDbPicker() {
  if (dbSwitchDisabled.value) return
  showDbPicker.value = !showDbPicker.value
  if (showDbPicker.value) {
    showSavedPicker.value = false
    dbPickerFilter.value = ''
    await nextTick()
    dbPickerSearchRef.value?.focus()
  }
}

function selectPickerDb(db: string) {
  emit('changeDatabase', db)
  showDbPicker.value = false
}

function clearPickerDb() {
  emit('changeDatabase', '')
  showDbPicker.value = false
}

function onDbPickerKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    e.preventDefault()
    showDbPicker.value = false
    dbPickerButton.value?.focus()
    return
  }
  if (e.key === 'Enter') {
    e.preventDefault()
    const list = filteredPickerDbs.value
    if (list.length === 1) selectPickerDb(list[0])
  }
}

const renamingQueryId = ref<string | null>(null)
const renameDraft = ref('')

function toggleSavedPicker() {
  showSavedPicker.value = !showSavedPicker.value
  if (showSavedPicker.value) {
    showDbPicker.value = false
  }
}

let renameInputEl: HTMLInputElement | null = null
function setRenameInput(el: unknown) {
  renameInputEl = el as HTMLInputElement | null
}

function beginRenameSavedQuery(id: string, currentTitle: string) {
  renamingQueryId.value = id
  renameDraft.value = currentTitle
  void nextTick(() => {
    renameInputEl?.focus()
    renameInputEl?.select()
  })
}

function commitRenameSavedQuery(id: string) {
  if (!renamingQueryId.value) return
  emit('renameSavedQuery', id, renameDraft.value)
  renamingQueryId.value = null
  renameDraft.value = ''
}

function cancelRenameSavedQuery() {
  renamingQueryId.value = null
  renameDraft.value = ''
}

function applySavedQueryItem(item: SavedQuery) {
  emit('applySavedQuery', item)
  showSavedPicker.value = false
}

defineExpose({
  closePopovers: () => {
    showDbPicker.value = false
    showSavedPicker.value = false
  },
})
</script>

<template>
  <div class="query-context-bar" :class="{ tx: inTransaction }">
    <div class="context-primary">
      <div class="context-execution">
        <slot name="run" />
      </div>
      <div class="context-target">
        <div class="query-conn-chip" :title="connectionMeta || connectionName">
          <span
            class="session-dot"
            :class="{ alive: sessionAlive }"
            :title="sessionAlive ? t('database.query.sessionAlive') : t('database.query.sessionDead')"
          />
          <span class="query-conn-name">{{ connectionName }}</span>
        </div>

        <span class="query-ctx-sep" aria-hidden="true">/</span>

        <div ref="dbPickerWrapRef" class="db-picker-wrap">
          <button
            ref="dbPickerButton"
            type="button"
            class="ui-btn ui-btn-xs db-picker-btn"
            :class="{ open: showDbPicker, empty: !database }"
            :disabled="dbSwitchDisabled"
            :title="database ? `${database} · ${dbSwitchTitle}` : dbSwitchTitle"
            :aria-expanded="showDbPicker"
            :aria-label="`${t('database.query.database')} · ${database || t('database.query.pickDatabase')}`"
            @click.stop="openDbPicker"
          >
            <span class="db-picker-label">{{ t('database.query.database') }}</span>
            <span class="db-picker-value">{{ database || t('database.query.pickDatabase') }}</span>
          </button>
          <div v-if="showDbPicker" class="db-picker-panel" @click.stop>
            <div class="db-picker-conn-hint">{{ t('database.query.connectionHint', { name: connectionName }) }}</div>
            <div class="db-picker-search-field">
              <input
                ref="dbPickerSearchRef"
                v-model="dbPickerFilter"
                class="ui-input ui-input-sm db-picker-search"
                type="text"
                :placeholder="t('database.query.searchDatabase')"
                @keydown="onDbPickerKeydown"
              />
              <button
                v-if="dbPickerFilter"
                type="button"
                class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-ghost ui-icon-btn-close db-picker-search-clear"
                :title="t('common.clear')"
                :aria-label="t('common.clear')"
                @click="dbPickerFilter = ''; dbPickerSearchRef?.focus()"
              >
                <AppIcon name="close" size="xs" />
              </button>
            </div>
            <div class="db-picker-list">
              <button
                type="button"
                class="db-picker-item muted"
                :class="{ active: !database }"
                @click="clearPickerDb"
              >
                {{ t('database.query.noDatabase') }}
              </button>
              <button
                v-for="db in filteredPickerDbs"
                :key="db"
                type="button"
                class="db-picker-item"
                :class="{ active: database === db }"
                @click="selectPickerDb(db)"
              >
                {{ db }}
              </button>
              <div v-if="filteredPickerDbs.length === 0" class="db-picker-empty">
                {{ dbPickerFilter ? t('database.query.noMatchDb') : t('database.query.noDatabases') }}
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
    <div class="context-secondary">
      <div class="context-transaction">
        <span
          class="ctx-chip mode"
          :class="{ active: inTransaction }"
          :title="commitModeLabel"
        >
          {{ commitModeLabel }}
          <template v-if="inTransaction"> · {{ durationText }}</template>
        </span>

        <div class="ctx-tx-actions">
          <button
            v-if="!inTransaction"
            type="button"
            class="ui-btn ui-btn-xs"
            :disabled="loading || !sessionAlive || readOnly"
            :title="readOnly ? t('database.query.readOnlyNoTx') : t('database.tx.beginTitle')"
            @click="emit('beginTx')"
          >
            {{ t('database.tx.begin') }}
          </button>
          <template v-else>
            <button
              type="button"
              class="ui-btn ui-btn-xs"
              :disabled="loading || !sessionAlive"
              @click="emit('commitTx')"
            >
              {{ t('database.tx.commit') }}
            </button>
            <button
              type="button"
              class="ui-btn ui-btn-xs ui-btn-danger"
              :disabled="loading || !sessionAlive"
              @click="emit('rollbackTx')"
            >
              {{ t('database.tx.rollback') }}
            </button>
          </template>
        </div>

        <span
          v-if="readOnly"
          class="ctx-chip ro on"
          :title="t('database.query.readOnlyOn')"
        >
          {{ t('database.query.readOnlyBadge') }}
        </span>
      </div>
      <div class="query-utilities">
        <slot name="save" />
        <div ref="savedPickerWrapRef" class="saved-picker-wrap">
          <button
            ref="savedPickerButton"
            type="button"
            class="ui-icon-btn ui-icon-btn-sm saved-picker-btn"
            :class="{ active: showSavedPicker }"
            :title="t('database.query.viewSavedScripts')"
            :aria-label="t('database.query.viewSavedScripts')"
            :aria-expanded="showSavedPicker"
            @click.stop="toggleSavedPicker"
          >
            <AppIcon name="folder" size="sm" />
          </button>

          <div v-if="showSavedPicker" class="saved-picker-panel" @click.stop>
            <div class="saved-picker-head">
              <strong>{{ t('database.query.savedTitle') }}</strong>
              <span v-if="savedQueries.length" class="saved-badge-count">{{ savedQueries.length }}</span>
            </div>
            <div class="saved-picker-list">
              <div v-if="savedQueries.length === 0" class="saved-picker-empty">
                {{ t('database.query.savedEmptyInline') }}
              </div>
              <template v-else>
                <div
                  v-for="row in savedQueries"
                  :key="row.id"
                  class="saved-picker-item"
                  @click="applySavedQueryItem(row)"
                >
                  <div class="saved-picker-meta" @click.stop>
                    <template v-if="renamingQueryId === row.id">
                      <input
                        :ref="setRenameInput"
                        v-model="renameDraft"
                        class="ui-input ui-input-sm saved-rename-input"
                        type="text"
                        maxlength="120"
                        @keydown.enter.prevent="commitRenameSavedQuery(row.id)"
                        @keydown.escape.prevent="cancelRenameSavedQuery"
                        @blur="commitRenameSavedQuery(row.id)"
                      />
                    </template>
                    <span
                      v-else
                      class="saved-picker-title-text"
                      :title="t('database.query.dblClickRename')"
                      @dblclick="beginRenameSavedQuery(row.id, row.title)"
                    >
                      {{ row.title }}
                    </span>

                    <div class="saved-picker-actions">
                      <button
                        type="button"
                        class="ui-icon-btn ui-icon-btn-sm saved-picker-action-btn"
                        :title="t('database.query.rename')"
                        :aria-label="t('database.query.rename')"
                        @click="beginRenameSavedQuery(row.id, row.title)"
                      >
                        <AppIcon name="edit" size="xs" />
                      </button>
                      <button
                        type="button"
                        class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-danger saved-picker-action-btn danger"
                        :title="t('common.delete')"
                        :aria-label="t('common.delete')"
                        @click="emit('deleteSavedQuery', row.id)"
                      >
                        <AppIcon name="delete" size="xs" />
                      </button>
                    </div>
                  </div>
                  <div class="saved-picker-sql" :title="row.sql">{{ truncateHistorySql(row.sql) }}</div>
                </div>
              </template>
            </div>
          </div>
        </div>
        <slot name="settings" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.query-context-bar {
  --query-toolbar-label-size: calc(14px * var(--ui-font-scale));
  display: flex;
  align-items: center;
  gap: 4px 14px;
  padding: 5px 12px;
  background: var(--bg-secondary);
  border-bottom: 1px solid var(--border-color);
  flex-shrink: 0;
  min-width: 0;
  overflow: visible;
  position: relative;
  z-index: 20;
}

.context-primary,
.context-secondary,
.context-target,
.context-transaction,
.query-utilities {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.context-primary,
.context-secondary {
  gap: 10px;
}

.context-primary {
  flex: 1;
}

.context-execution,
.context-secondary,
.query-utilities {
  flex-shrink: 0;
}

.context-target,
.query-utilities {
  border-inline-start: 1px solid var(--border-color);
  padding-inline-start: 8px;
}

.query-context-bar.tx {
  background: color-mix(in srgb, var(--warning) 8%, var(--bg-secondary));
}

.ctx-chip {
  display: inline-flex;
  align-items: center;
  height: 24px;
  padding: 0 6px;
  border-radius: 4px;
  font-size: var(--font-ui);
  line-height: var(--line-ui);
  color: var(--text-secondary);
  white-space: nowrap;
}

.ctx-chip.mode.active {
  color: var(--warning);
  font-weight: 700;
}

.ctx-chip.mode:not(.active) {
  padding-inline: 0;
}

.ctx-chip.ro {
  font-weight: 600;
}

.ctx-chip.ro.on {
  color: var(--warning);
  background: color-mix(in srgb, var(--warning) 12%, transparent);
}

.ctx-tx-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.ctx-tx-actions .ui-btn,
.db-picker-btn {
  font-size: var(--query-toolbar-label-size);
  line-height: var(--line-ui);
  min-height: calc(1lh + 4px);
}

.query-conn-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding-inline-start: 2px;
  font-size: var(--font-ui);
  min-width: 0;
  max-width: min(180px, 48%);
}

.query-conn-name {
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-width: 0;
}

.session-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-secondary);
  opacity: 0.55;
}

.session-dot.alive {
  background: var(--success);
  opacity: 1;
}

.query-ctx-sep {
  color: var(--text-secondary);
  opacity: 0.5;
  font-weight: 600;
}

.db-picker-wrap {
  position: relative;
  flex-shrink: 1;
  max-width: min(240px, 64%);
  min-width: 0;
}

.db-picker-btn {
  max-width: 100%;
}

.db-picker-btn.open {
  color: var(--text-primary);
  background: var(--tab-selected-surface);
}

.db-picker-label {
  color: var(--text-secondary);
  font-weight: 600;
  flex-shrink: 0;
}

.db-picker-value {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-family: var(--font-mono, 'Cascadia Code', 'Fira Code', Consolas, monospace);
  font-weight: 600;
}

.db-picker-btn.empty .db-picker-value {
  color: var(--text-secondary);
  font-family: inherit;
  font-weight: 500;
}

.db-picker-panel {
  position: absolute;
  top: calc(100% + 4px);
  inset-inline-start: 0;
  z-index: 80;
  width: min(280px, 48cqw);
  max-height: 280px;
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border-color);
  border-radius: 8px;
  background: var(--bg-secondary);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.35);
  overflow: hidden;
}

.db-picker-conn-hint {
  padding: 6px 10px 4px;
  font-size: 11px;
  color: var(--text-secondary);
  border-bottom: 1px solid var(--border-color);
}

.db-picker-search-field {
  position: relative;
  margin: 6px 8px;
  width: calc(100% - 16px);
}

.db-picker-search {
  width: 100%;
  padding-right: 34px;
}

.db-picker-search-clear {
  position: absolute;
  top: 50%;
  right: 4px;
  transform: translateY(-50%);
  width: 24px !important;
  height: 24px !important;
}

.db-picker-list {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 0 4px 6px;
}

.db-picker-item {
  display: block;
  width: 100%;
  padding: 6px 10px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  font-family: var(--font-mono, 'Cascadia Code', 'Fira Code', Consolas, monospace);
  text-align: left;
  cursor: pointer;
}

.db-picker-item:hover {
  background: var(--hover-bg);
}

.db-picker-item.active {
  background: var(--tab-selected-surface);
  font-weight: 600;
}

.db-picker-item.muted {
  font-family: inherit;
  color: var(--text-secondary);
}

.db-picker-empty {
  padding: 12px 10px;
  font-size: 12px;
  color: var(--text-secondary);
  text-align: center;
}

.saved-picker-wrap {
  position: relative;
  flex-shrink: 0;
}

.saved-badge-count {
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: var(--accent);
  color: var(--accent-foreground);
  border-radius: 10px;
  font-size: 9px;
  line-height: 1;
  font-variant-numeric: tabular-nums;
  padding: 0 4px;
  height: 14px;
  min-width: 14px;
  font-weight: 700;
}

.saved-picker-panel {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 90;
  width: min(340px, 80cqw);
  max-height: 320px;
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border-color);
  border-radius: 8px;
  background: var(--bg-secondary);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.35);
  overflow: hidden;
}

.saved-picker-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px 4px;
  font-size: 11px;
  font-weight: 700;
  color: var(--text-secondary);
  border-bottom: 1px solid var(--border-color);
}

.saved-picker-list {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 4px;
}

.saved-picker-empty {
  padding: 20px 10px;
  font-size: 11px;
  color: var(--text-secondary);
  text-align: center;
  line-height: 1.4;
}

.saved-picker-item {
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: 100%;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border-color);
  background: transparent;
  cursor: pointer;
  border-radius: 4px;
}

.saved-picker-item:last-child {
  border-bottom: none;
}

.saved-picker-item:hover {
  background: var(--hover-bg);
}

.saved-picker-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
  min-width: 0;
}

.saved-picker-title-text {
  font-size: 11px;
  line-height: 18px;
  font-weight: 600;
  color: var(--text-primary);
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.saved-picker-actions {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: 2px;
}

/* Compact size so actions fit the 18px title line of a saved-query row. */
.saved-picker-action-btn {
  width: 18px;
  height: 18px;
}

.saved-picker-sql {
  font-size: 10px;
  font-family: var(--font-mono, monospace);
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  opacity: 0.8;
}

@container db-query (max-width: 840px) {
  .query-context-bar {
    flex-direction: column;
    align-items: stretch;
  }

  .context-primary,
  .context-secondary {
    justify-content: space-between;
  }

  .context-transaction {
    flex-wrap: wrap;
    row-gap: 3px;
  }

  .context-target,
  .query-utilities {
    border-inline-start: 0;
    padding-inline-start: 0;
  }

  .db-picker-panel {
    inset-inline-start: auto;
    inset-inline-end: 0;
  }
}

@container db-query (max-width: 480px) {
  .db-picker-label {
    display: none;
  }
}
</style>
