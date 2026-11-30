<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import type { DataTab, DbTableCriteria, StructureTab } from '@/domain/database/types'
import DbDataTab from './DbDataTab.vue'
import DbStructureTab from './DbStructureTab.vue'
import AppIcon from '../icons/AppIcon.vue'

const { t } = useI18n()

const props = defineProps<{
  tab: DataTab
  connectionName: string
  connectionMeta: string
}>()

const emit = defineEmits<{
  setPanel: [panel: 'data' | 'structure']
  sort: [col: string]
  pageDelta: [delta: number]
  jumpPage: [raw: string | number]
  pageSize: [size: number]
  refresh: []
  refreshStructure: []
  startInsert: []
  saveDirty: []
  discardDirty: []
  deleteSelected: []
  copyResult: []
  exportCsv: []
  exportJson: []
  exportAll: []
  applyCriteria: [criteria: DbTableCriteria]
  toggleSelect: [rowIndex: number]
  startEdit: [rowIndex: number, col: string]
  editKeydown: [e: KeyboardEvent]
  editBlur: []
  setInsertCell: [col: string, value: string]
  saveInsert: []
  cancelInsert: []
}>()

const structureTab = computed((): StructureTab => ({
  id: props.tab.id,
  kind: 'structure',
  connectionId: props.tab.connectionId,
  title: props.tab.title,
  database: props.tab.database,
  table: props.tab.table,
  loading: props.tab.structureLoading,
  error: props.tab.structureError,
  columns: props.tab.columnsMeta,
  indexes: props.tab.indexes,
  createSql: props.tab.createSql,
}))
</script>

<template>
  <div class="table-workspace">
    <div class="table-panel-head">
      <div class="panel-path" :title="`${connectionName} / ${tab.database} / ${tab.table}\n${connectionMeta}`">
        <AppIcon name="table" size="sm" aria-hidden="true" />
        <span>{{ connectionName }} / {{ tab.database }}</span>
        <span aria-hidden="true">/</span>
        <strong>{{ tab.table }}</strong>
      </div>
      <div class="table-panel-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          class="panel-tab"
          :class="{ active: tab.panel === 'data' }"
          :aria-selected="tab.panel === 'data'"
          @click="emit('setPanel', 'data')"
        >
          <AppIcon name="table" size="xs" />
          {{ t('database.data.panelData') }}
        </button>
        <button
          type="button"
          role="tab"
          class="panel-tab"
          :class="{ active: tab.panel === 'structure' }"
          :aria-selected="tab.panel === 'structure'"
          @click="emit('setPanel', 'structure')"
        >
          <AppIcon name="columns" size="xs" />
          {{ t('database.data.panelStructure') }}
        </button>
      </div>
    </div>

    <DbDataTab
      v-if="tab.panel === 'data'"
      :tab="tab"
      :connection-name="connectionName"
      :connection-meta="connectionMeta"
      :hide-breadcrumb="true"
      @sort="emit('sort', $event)"
      @page-delta="emit('pageDelta', $event)"
      @jump-page="emit('jumpPage', $event)"
      @page-size="emit('pageSize', $event)"
      @refresh="emit('refresh')"
      @start-insert="emit('startInsert')"
      @save-dirty="emit('saveDirty')"
      @discard-dirty="emit('discardDirty')"
      @delete-selected="emit('deleteSelected')"
      @copy-result="emit('copyResult')"
      @export-csv="emit('exportCsv')"
      @export-json="emit('exportJson')"
      @export-all="emit('exportAll')"
      @apply-criteria="emit('applyCriteria', $event)"
      @toggle-select="emit('toggleSelect', $event)"
      @start-edit="(r, c) => emit('startEdit', r, c)"
      @edit-keydown="emit('editKeydown', $event)"
      @edit-blur="emit('editBlur')"
      @set-insert-cell="(c, v) => emit('setInsertCell', c, v)"
      @save-insert="emit('saveInsert')"
      @cancel-insert="emit('cancelInsert')"
    />

    <DbStructureTab
      v-else
      :tab="structureTab"
      :connection-name="connectionName"
      :connection-meta="connectionMeta"
      :hide-breadcrumb="true"
      @refresh="emit('refreshStructure')"
    />
  </div>
</template>

<style scoped>
.table-workspace {
  flex: 1;
  min-height: 0;
  min-width: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  container-type: inline-size;
  container-name: db-table;
}

.table-panel-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 0 10px 0 12px;
  min-height: 36px;
  border-bottom: 1px solid var(--border-color);
  background: var(--bg-secondary);
  flex-shrink: 0;
}

.table-panel-tabs {
  display: flex;
  align-items: center;
  flex-shrink: 0;
}

.panel-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 36px;
  padding: 0 12px;
  border: none;
  border-bottom: 2px solid transparent;
  background: none;
  color: var(--text-secondary);
  font-size: var(--font-ui);
  cursor: pointer;
}

.panel-tab:hover {
  color: var(--text-primary);
}

.panel-tab.active {
  color: var(--text-primary);
  border-bottom-color: var(--accent);
  font-weight: 600;
}

.panel-path {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-size: var(--font-ui);
  color: var(--text-secondary);
}

.panel-path > :is(span, strong) {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.panel-path strong {
  flex-shrink: 0;
  max-width: 55%;
  color: var(--text-primary);
  font-weight: 600;
}
</style>
