<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { DataTab, DbTableCriteria } from '@/domain/database/types'
import type { DbColumnFilter } from '@shared/types/database'
import { DB_MAX_COLUMN_FILTERS } from '@shared/dbBrowseFilters'
import {
  formatCell,
  isBlobPlaceholder,
  sortIndicator,
} from '@/domain/database/dbFormat'
import { fitFixedElement } from '@/utils/shared/popupPosition'
import { useOutsideDismiss } from '@/composables/shared/useOutsideDismiss'
import { DB_PAGE_SIZE_OPTIONS } from '@/utils/database/dbSettingsDefaults'
import DbTableFilters from './DbTableFilters.vue'
import AppIcon from '../icons/AppIcon.vue'

const { t } = useI18n()

const props = withDefaults(
  defineProps<{
    tab: DataTab
    connectionName: string
    connectionMeta: string
    /** When embedded in table workspace, parent shows path + panel tabs */
    hideBreadcrumb?: boolean
  }>(),
  { hideBreadcrumb: false },
)

const emit = defineEmits<{
  sort: [col: string]
  pageDelta: [delta: number]
  jumpPage: [raw: string | number]
  pageSize: [size: number]
  refresh: []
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

const moreOpen = ref(false)
const moreMenuRef = ref<HTMLElement | null>(null)
const moreBtnRef = ref<HTMLButtonElement | null>(null)
const cellMenuRef = ref<HTMLElement | null>(null)

type CellMenuState = {
  x: number
  y: number
  col: string
  value: unknown
}
const cellMenu = ref<CellMenuState | null>(null)

const autoColWidths = ref(new Map<string, number>())
const MIN_COL_W = 48
const MAX_COL_W = 420
/** ~11px mono: latin ~6.6px, CJK ~11px — use mixed estimate */
const CHAR_W = 6.8
const CELL_PAD = 20 // horizontal padding + sort/pk chrome
/** Sample at most this many rows for width (perf on large pages) */
const WIDTH_SAMPLE_ROWS = 80

let resizeState: { tabId: string; col: string; startX: number; startW: number } | null = null

function measureTextWidth(text: string): number {
  if (!text) return 0
  let w = 0
  for (const ch of text) {
    // Full-width / CJK roughly double mono cell
    const code = ch.codePointAt(0) || 0
    w += code > 0xff ? CHAR_W * 1.65 : CHAR_W
  }
  return w
}

function estimateColWidth(col: string, result: NonNullable<DataTab['result']>): number {
  let maxCharsVisual = measureTextWidth(col) + (props.tab.pkColumns.includes(col) ? 14 : 0)
  const rows = result.rows
  const n = Math.min(rows.length, WIDTH_SAMPLE_ROWS)
  for (let i = 0; i < n; i++) {
    const raw = formatCell(rows[i]?.[col])
    // Cap per-cell sample so one huge JSON doesn't force max always early
    const sample = raw.length > 80 ? raw.slice(0, 80) : raw
    const w = measureTextWidth(sample)
    if (w > maxCharsVisual) maxCharsVisual = w
  }
  const px = Math.ceil(maxCharsVisual + CELL_PAD)
  // Prefer slightly roomy for tiny int columns, but keep short
  return Math.min(MAX_COL_W, Math.max(MIN_COL_W, px))
}

const filterColumns = computed(() => props.tab.result?.columns ?? props.tab.columnsMeta.map((column) => column.name))
const hasFilters = computed(() => !!props.tab.columnFilters?.length || !!props.tab.whereFilter.trim())

watch(
  () => [props.tab.id, props.tab.result, props.tab.pkColumns] as const,
  ([, result]) => {
    autoColWidths.value = new Map(result?.columns.map((col) => [col, estimateColWidth(col, result)]))
  },
  { immediate: true },
)

function colWidth(col: string): number {
  const manual = props.tab.columnWidths
  if (manual && Object.prototype.hasOwnProperty.call(manual, col)) return manual[col]
  return autoColWidths.value.get(col) ?? MIN_COL_W + 40
}

function onPageJump(event: Event) {
  const field = event.currentTarget as HTMLInputElement
  emit('jumpPage', field.value)
  field.value = String(props.tab.page)
}

function onPageSizeChange(event: Event) {
  const field = event.currentTarget as HTMLSelectElement
  emit('pageSize', Number(field.value))
  field.value = String(props.tab.pageSize)
}

function onResizeStart(e: MouseEvent, col: string) {
  e.preventDefault()
  e.stopPropagation()
  resizeState = { tabId: props.tab.id, col, startX: e.clientX, startW: colWidth(col) }
  window.addEventListener('mousemove', onResizeMove)
  window.addEventListener('mouseup', onResizeEnd)
}

function onResizeMove(e: MouseEvent) {
  if (!resizeState || resizeState.tabId !== props.tab.id) return
  const next = Math.min(
    MAX_COL_W,
    Math.max(MIN_COL_W, resizeState.startW + (e.clientX - resizeState.startX)),
  )
  props.tab.columnWidths = { ...props.tab.columnWidths, [resizeState.col]: next }
}

function onResizeEnd() {
  resizeState = null
  window.removeEventListener('mousemove', onResizeMove)
  window.removeEventListener('mouseup', onResizeEnd)
}

function openCellMenu(e: MouseEvent, col: string, value: unknown) {
  e.preventDefault()
  moreOpen.value = false
  const point = { x: e.clientX, y: e.clientY }
  cellMenu.value = { ...point, col, value }
  const opened = cellMenu.value
  void nextTick(() => {
    if (!cellMenuRef.value || cellMenu.value !== opened) return
    const pos = fitFixedElement(cellMenuRef.value, point)
    opened.x = pos.left
    opened.y = pos.top
  })
}

function closeCellMenu() {
  cellMenu.value = null
}

const canFilterCellValue = computed(() => {
  const value = cellMenu.value?.value
  return value == null || (typeof value !== 'object' && String(value).length <= 2000 && !String(value).includes('\0'))
})
const cellFilterDisabled = computed(() =>
  props.tab.loading || props.tab.saving || (props.tab.columnFilters?.length ?? 0) >= DB_MAX_COLUMN_FILTERS,
)

function applyCellFilter(op: 'eq' | 'ne' | 'is_null' | 'is_not_null') {
  const cell = cellMenu.value
  if (!cell || cellFilterDisabled.value) return
  const filter: DbColumnFilter = { column: cell.col, op }
  if (op === 'eq' || op === 'ne') {
    if (!canFilterCellValue.value) return
    if (cell.value == null) filter.op = op === 'eq' ? 'is_null' : 'is_not_null'
    else filter.value = String(cell.value)
  }
  const applied = props.tab.columnFilters ?? []
  closeCellMenu()
  if (applied.some((item) => item.column === filter.column && item.op === filter.op && item.value === filter.value)) return
  emit('applyCriteria', { where: props.tab.whereFilter, filters: [...applied, filter] })
}

function toggleMore() {
  moreOpen.value = !moreOpen.value
  cellMenu.value = null
}

function runExport(kind: 'copy' | 'csv' | 'json' | 'all') {
  moreOpen.value = false
  if (kind === 'copy') emit('copyResult')
  else if (kind === 'csv') emit('exportCsv')
  else if (kind === 'json') emit('exportJson')
  else emit('exportAll')
}

useOutsideDismiss(moreOpen, () => { moreOpen.value = false }, () => [moreBtnRef.value, moreMenuRef.value])
useOutsideDismiss(() => !!cellMenu.value, closeCellMenu, () => [cellMenuRef.value])
watch(() => props.tab.id, () => {
  moreOpen.value = false
  closeCellMenu()
  onResizeEnd()
})
onBeforeUnmount(onResizeEnd)

const dataDisplayRows = computed(() => {
  const tab = props.tab
  if (!tab.result) return [] as Array<{ row: Record<string, unknown>; index: number }>
  return tab.result.rows.map((row, index) => ({
    row: (tab.dirty[index] || row) as Record<string, unknown>,
    index,
  }))
})

function dataCellValue(rowIndex: number, col: string): unknown {
  const tab = props.tab
  const dirty = tab.dirty[rowIndex]
  if (dirty && col in dirty) return dirty[col]
  return tab.result?.rows[rowIndex]?.[col]
}

function isDataCellDirty(rowIndex: number, col: string): boolean {
  const tab = props.tab
  const dirty = tab.dirty[rowIndex]
  if (!dirty || !(col in dirty)) return false
  const orig = tab.result?.rows[rowIndex]?.[col]
  return String(dirty[col] ?? '') !== String(orig ?? '') || (dirty[col] == null) !== (orig == null)
}

const maxPage = computed(() => {
  const tab = props.tab
  if (!tab.result) return 1
  const mode = tab.result.totalMode || 'exact'
  if (mode === 'unknown') {
    return Math.max(1, tab.page + (tab.result.hasNext ? 1 : 0), Math.ceil(Math.max(tab.result.total, 1) / tab.pageSize))
  }
  return Math.max(1, Math.ceil(Math.max(tab.result.total, 1) / tab.pageSize))
})

const totalRowsLabel = computed(() => {
  const r = props.tab.result
  if (!r) return ''
  const mode = r.totalMode || 'exact'
  if (mode === 'estimated') return t('database.data.totalRowsEstimated', { n: r.total })
  if (mode === 'unknown') {
    return r.hasNext
      ? t('database.data.totalRowsUnknownMore', { n: r.total })
      : t('database.data.totalRowsUnknown', { n: r.total })
  }
  return t('database.data.totalRows', { n: r.total })
})

const nextDisabled = computed(() => {
  const tab = props.tab
  if (tab.loading || tab.saving || !tab.result) return true
  if (tab.result.hasNext === true) return false
  if (tab.result.hasNext === false) return true
  return tab.page * tab.pageSize >= tab.result.total
})

const dirtyCount = computed(() => Object.keys(props.tab.dirty).length)

const prevPageDisabled = computed(() => props.tab.loading || props.tab.saving || !props.tab.result || props.tab.page < 2)

const cellMenuPreview = computed(() => {
  const m = cellMenu.value
  if (!m) return ''
  if (m.value == null) return 'NULL'
  const s = formatCell(m.value)
  return s.length > 40 ? `${s.slice(0, 40)}…` : s
})
</script>

<template>
  <div class="table-view">
    <div class="table-toolbar">
      <DbTableFilters
        :tab-id="tab.id"
        :columns="filterColumns"
        :filters="tab.columnFilters"
        :where="tab.whereFilter"
        :busy="tab.loading || tab.saving"
        @apply="emit('applyCriteria', $event)"
      >
        <template #actions>
          <div class="toolbar-row table-actions">
            <button
              type="button"
              class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm"
              :disabled="tab.loading || tab.saving"
              :title="t('database.data.refreshTitle')"
              :aria-label="t('database.data.refresh')"
              @click="emit('refresh')"
            >
              <AppIcon name="refresh" size="sm" />
            </button>
            <!-- edit actions -->
            <div class="tool-group edit" :class="{ 'has-dirty': dirtyCount !== 0 }">
              <button
                type="button"
                class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm"
                :disabled="!tab.result || tab.saving || tab.pkColumns.length === 0"
                :title="t('database.data.addRowTitle')"
                :aria-label="t('database.data.addRowTitle')"
                @click="emit('startInsert')"
              >
                <AppIcon name="plus" size="sm" />
              </button>
              <button
                type="button"
                class="ui-btn ui-btn-ghost ui-btn-xs"
                :class="{ 'is-dirty-action': dirtyCount !== 0 }"
                :disabled="dirtyCount === 0 || tab.saving"
                :title="t('database.data.saveTitle')"
                @click="emit('saveDirty')"
              >
                {{ t('database.data.save') }}{{ dirtyCount ? ` (${dirtyCount})` : '' }}
              </button>
              <button
                type="button"
                class="ui-btn ui-btn-ghost ui-btn-xs"
                :disabled="dirtyCount === 0 || tab.saving"
                @click="emit('discardDirty')"
              >
                {{ t('database.data.discard') }}
              </button>
              <button
                type="button"
                class="ui-btn ui-btn-xs ui-btn-danger"
                :disabled="tab.selected.length === 0 || tab.saving || tab.pkColumns.length === 0"
                @click="emit('deleteSelected')"
              >
                {{ t('database.data.delete') }}
              </button>
            </div>

            <!-- export overflow -->
            <div class="tool-group more-wrap">
              <button
                ref="moreBtnRef"
                type="button"
                class="ui-btn ui-btn-ghost ui-btn-xs"
                :title="t('database.data.moreActions')"
                :aria-label="t('database.data.moreActions')"
                :disabled="!tab.result && !tab.loading"
                @click="toggleMore"
              >
                <AppIcon name="more" size="sm" />
              </button>
              <div v-if="moreOpen" ref="moreMenuRef" class="ui-menu ui-menu-anchored" role="menu">
                <button type="button" class="ui-menu-item" role="menuitem" :disabled="!tab.result" @click="runExport('copy')">
                  {{ t('database.data.copy') }}
                </button>
                <button type="button" class="ui-menu-item" role="menuitem" :disabled="!tab.result" @click="runExport('csv')">
                  {{ t('database.data.exportCsvTitle') }}
                </button>
                <button type="button" class="ui-menu-item" role="menuitem" :disabled="!tab.result" @click="runExport('json')">
                  {{ t('database.data.exportJsonTitle') }}
                </button>
                <button type="button" class="ui-menu-item" role="menuitem" :disabled="tab.loading" @click="runExport('all')">
                  {{ t(hasFilters ? 'database.data.exportFiltered' : 'database.data.exportAll') }}
                </button>
              </div>
            </div>
          </div>
        </template>
      </DbTableFilters>
    </div>

    <div v-if="tab.loading" class="grid-empty table-state">{{ t('database.data.loading') }}</div>
    <div v-else-if="tab.error" class="err-panel table-state">{{ tab.error }}</div>
    <div v-else-if="tab.result" class="grid-scroll">
      <table class="sheet editable-sheet">
        <thead>
          <tr>
            <th class="rn sel">{{ t('database.data.selectCol') }}</th>
            <th class="rn">#</th>
            <th
              v-for="col in tab.result.columns"
              :key="col"
              class="sortable"
              :class="{ sorted: tab.sort?.col === col, pk: tab.pkColumns.includes(col) }"
              :style="{ width: colWidth(col) + 'px', minWidth: colWidth(col) + 'px', maxWidth: colWidth(col) + 'px' }"
              :title="tab.pkColumns.includes(col) ? t('database.data.pkColumnTitle', { col }) : col"
              @click="emit('sort', col)"
            >
              <span class="th-inner">
                <AppIcon v-if="tab.pkColumns.includes(col)" name="key" size="xs" class="col-pk-icon" />
                <span class="th-label">{{ col }}{{ sortIndicator(tab.sort, col) }}</span>
              </span>
              <span
                class="col-resizer"
                title=""
                @mousedown="onResizeStart($event, col)"
                @click.stop
              />
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="tab.inserting" class="insert-row">
            <td class="rn sel"></td>
            <td class="rn">+</td>
            <td
              v-for="col in tab.result.columns"
              :key="'ins-' + col"
              :style="{ width: colWidth(col) + 'px', minWidth: colWidth(col) + 'px', maxWidth: colWidth(col) + 'px' }"
            >
              <input
                class="cell-edit-input"
                :value="tab.inserting[col] == null ? '' : String(tab.inserting[col])"
                :placeholder="tab.inserting[col] == null ? 'NULL' : ''"
                @input="emit('setInsertCell', col, ($event.target as HTMLInputElement).value)"
              />
            </td>
          </tr>
          <tr v-if="tab.inserting" class="insert-actions-row">
            <td :colspan="tab.result.columns.length + 2">
              <button type="button" class="ui-btn ui-btn-sm" :disabled="tab.saving" @click="emit('saveInsert')">
                {{ t('database.data.confirmInsert') }}
              </button>
              <button type="button" class="ui-btn ui-btn-sm" :disabled="tab.saving" @click="emit('cancelInsert')">
                {{ t('database.data.cancel') }}
              </button>
            </td>
          </tr>
          <tr
            v-for="item in dataDisplayRows"
            :key="item.index"
            :class="{ dirty: !!tab.dirty[item.index], selected: tab.selected.includes(item.index) }"
          >
            <td class="rn sel">
              <input
                type="checkbox"
                :checked="tab.selected.includes(item.index)"
                @change="emit('toggleSelect', item.index)"
              />
            </td>
            <td class="rn">{{ (tab.page - 1) * tab.pageSize + item.index + 1 }}</td>
            <td
              v-for="col in tab.result.columns"
              :key="col"
              class="cell-editable"
              :class="{
                nul: dataCellValue(item.index, col) == null,
                dirty: isDataCellDirty(item.index, col),
                blob: isBlobPlaceholder(dataCellValue(item.index, col)),
                editing: tab.editCell?.rowIndex === item.index && tab.editCell?.col === col,
              }"
              :style="{ width: colWidth(col) + 'px', minWidth: colWidth(col) + 'px', maxWidth: colWidth(col) + 'px' }"
              @dblclick="emit('startEdit', item.index, col)"
              @contextmenu="openCellMenu($event, col, dataCellValue(item.index, col))"
            >
              <template v-if="tab.editCell?.rowIndex === item.index && tab.editCell?.col === col">
                <div class="cell-edit-wrap" @click.stop>
                  <input
                    class="cell-edit-input"
                    :value="tab.editDraft"
                    autofocus
                    :title="t('database.data.editNullHint')"
                    @input="tab.editDraft = ($event.target as HTMLInputElement).value"
                    @keydown="emit('editKeydown', $event)"
                    @blur="emit('editBlur')"
                  />
                </div>
              </template>
              <template v-else>
                {{ formatCell(dataCellValue(item.index, col)) }}
              </template>
            </td>
          </tr>
        </tbody>
      </table>
      <div v-if="dataDisplayRows.length === 0 && !tab.inserting" class="grid-empty">
        {{ t(hasFilters ? 'database.data.noMatch' : 'database.data.emptyTable') }}
      </div>
    </div>

    <div class="table-footer toolbar-row">
      <!-- meta: pk + row count -->
      <div class="meta-strip">
        <template v-if="!hideBreadcrumb">
          <span class="bc-conn" :title="connectionMeta">{{ connectionName }}</span>
          <span class="sep">/</span>
          <span>{{ tab.database }}</span>
          <span class="sep">/</span>
          <strong>{{ tab.table }}</strong>
        </template>
        <span
          v-if="tab.pkColumns.length"
          class="tag pk-tag"
          :title="t('database.data.pkColumnsTitle', { cols: tab.pkColumns.join(', ') })"
        >
          <AppIcon name="key" size="xs" class="pk-icon" />
          {{ t('database.data.pkLabel') }} {{ tab.pkColumns.join(', ') }}
        </span>
        <span v-else class="tag warn-tag" :title="t('database.data.noPkTitle')">{{ t('database.data.noPk') }}</span>
        <span v-if="tab.result" class="row-total" role="status">{{ totalRowsLabel }}</span>
      </div>

      <!-- pager -->
      <div class="tool-group pager">
        <button
          type="button"
          class="ui-btn ui-btn-ghost ui-btn-xs"
          :disabled="prevPageDisabled"
          :title="t('database.data.prevPage')"
          :aria-label="t('database.data.prevPage')"
          @click="emit('pageDelta', -1)"
        >
          ‹
        </button>
        <span class="page-info page-jump">
          <span class="page-of-label">{{ t('database.data.pageOf') }}</span>
          <input
            class="ui-input ui-input-sm page-input"
            type="number"
            min="1"
            :value="tab.page"
            :disabled="tab.loading || tab.saving || !tab.result"
            @change="onPageJump"
            :aria-label="t('database.data.pageOf')"
            :max="maxPage"
            @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
          />
          / {{ maxPage }}
        </span>
        <button
          type="button"
          class="ui-btn ui-btn-ghost ui-btn-xs"
          :disabled="nextDisabled"
          :title="t('database.data.nextPage')"
          :aria-label="t('database.data.nextPage')"
          @click="emit('pageDelta', 1)"
        >
          ›
        </button>
        <select
          class="ui-select ui-input-sm page-size-select"
          :value="tab.pageSize"
          :disabled="tab.loading || tab.saving"
          :aria-label="t('database.data.rowsPerPage')"
          @change="onPageSizeChange"
        >
          <option v-for="n in DB_PAGE_SIZE_OPTIONS" :key="n" :value="n">{{ t('database.data.perPage', { n }) }}</option>
        </select>
      </div>
    </div>

    <!-- cell context menu: filter by value -->
    <Teleport to="body">
      <div
        v-if="cellMenu"
        ref="cellMenuRef"
        class="db-cell-menu"
        :style="{ left: cellMenu.x + 'px', top: cellMenu.y + 'px' }"
        role="menu"
        @mousedown.stop
      >
        <div class="db-cell-menu-head" :title="String(cellMenu.col)">
          {{ cellMenu.col }}
          <span class="db-cell-menu-val">{{ cellMenuPreview }}</span>
        </div>
        <button type="button" role="menuitem" :disabled="cellFilterDisabled || !canFilterCellValue" @click="applyCellFilter('eq')">
          {{ t('database.data.filterEq') }}
        </button>
        <button type="button" role="menuitem" :disabled="cellFilterDisabled || !canFilterCellValue" @click="applyCellFilter('ne')">
          {{ t('database.data.filterNe') }}
        </button>
        <button type="button" role="menuitem" :disabled="cellFilterDisabled" @click="applyCellFilter('is_null')">
          {{ t('database.data.filterIsNull') }}
        </button>
        <button type="button" role="menuitem" :disabled="cellFilterDisabled" @click="applyCellFilter('is_not_null')">
          {{ t('database.data.filterIsNotNull') }}
        </button>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.table-view {
  --table-pk-color: light-dark(#255d8a, #a0c7e7);
  flex: 1;
  min-height: 0;
  min-width: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
}

.table-toolbar {
  flex-shrink: 0;
  border-bottom: 1px solid var(--border-color);
  background: var(--bg-secondary);
  font-size: 12px;
  color: var(--text-secondary);
}

.toolbar-row {
  --tb-h: 26px;
  --tb-fs: 11px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 8px;
  flex-wrap: nowrap;
  min-width: 0;
}

.meta-strip {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  flex-wrap: nowrap;
  flex: 0 1 auto;
  overflow: hidden;
  font-size: 12px;
}

.meta-strip .bc-conn {
  font-weight: 600;
  color: var(--accent);
  max-width: 120px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.meta-strip strong {
  color: var(--text-primary);
}

.meta-strip .sep {
  opacity: 0.5;
}

.meta-strip .tag {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-size: 10px;
  padding: 1px 6px;
  border-radius: 999px;
}

.row-total {
  opacity: 0.8;
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}

.table-actions {
  padding: 0;
  justify-content: flex-end;
  gap: 5px;
}

.table-footer {
  flex-shrink: 0;
  flex-wrap: wrap;
  justify-content: space-between;
  border-top: 1px solid var(--border-color);
  background: var(--bg-secondary);
}

.tool-group {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: nowrap;
  flex-shrink: 0;
}

.tool-group + .tool-group {
  padding-left: 8px;
  border-left: 1px solid var(--border-color);
}

.page-jump {
  display: inline-flex;
  align-items: center;
  height: var(--tb-h);
  gap: 3px;
}

.page-info {
  font-size: 12px;
  line-height: var(--tb-h);
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}

/* One metric for buttons / number / native <select> — global .ui-input
 * line-height is tied to --control-h (36px) and makes 100/页 sit off the
 * 刷新 baseline. Beat .ui-select.ui-input-sm (32px) with higher specificity.
 * Toolbar actions use ui-btn-xs (26px / 11px) like the query result bar. */
.toolbar-row :deep(.ui-btn-xs),
.toolbar-row :deep(.ui-input-sm),
.toolbar-row :deep(select.ui-select.ui-input-sm) {
  box-sizing: border-box;
  height: var(--tb-h);
  min-height: var(--tb-h);
  max-height: var(--tb-h);
  font-size: var(--tb-fs);
  font-weight: 500;
  line-height: calc(var(--tb-h) - 2px);
  flex-shrink: 0;
}

.toolbar-row :deep(.ui-btn-xs) {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0 7px;
  line-height: 1;
}

.toolbar-row .ui-icon-btn {
  width: var(--tb-h);
  height: var(--tb-h);
}

.page-input {
  width: 44px;
  text-align: center;
  padding: 0 2px;
}

.page-input::-webkit-outer-spin-button,
.page-input::-webkit-inner-spin-button {
  -webkit-appearance: none;
  margin: 0;
}

.toolbar-row select.ui-select.ui-input-sm.page-size-select {
  width: auto;
  min-width: 4.75em;
  padding: 0 22px 0 8px;
  background-position: right 6px center;
  vertical-align: middle;
}

.tool-group.edit.has-dirty .is-dirty-action {
  border-color: color-mix(in srgb, var(--warning) 55%, var(--border-color));
  color: var(--warning);
  font-weight: 600;
}

.more-wrap {
  position: relative;
  border-left: 1px solid var(--border-color);
  padding-left: 8px;
}

.more-wrap .ui-menu-anchored {
  right: 0;
  top: calc(100% + 4px);
  min-width: 132px;
}

@container db-table (max-width: 560px) {
  .page-of-label {
    display: none;
  }

  .toolbar-row {
    gap: 4px;
  }
}

.table-state,
.grid-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
}

.sheet {
  width: max-content;
  min-width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  font-size: var(--db-font-size, 13px);
  font-family: var(--db-font-family, var(--font-mono, 'Cascadia Code', 'Fira Code', Consolas, monospace));
  table-layout: fixed;
}

.sheet th,
.sheet td {
  border-right: 1px solid var(--border-color);
  border-bottom: 1px solid var(--border-color);
  padding: 4px 8px;
  text-align: left;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  line-height: 1.3;
}

.sheet th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  font-weight: 600;
  font-family: inherit;
  user-select: none;
  letter-spacing: 0.01em;
  /* sticky + resizer handle */
  overflow: visible;
}

.sheet th.sortable {
  cursor: pointer;
  position: sticky;
}

.th-inner {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  max-width: 100%;
  overflow: hidden;
}

.th-label {
  overflow: hidden;
  text-overflow: ellipsis;
}

.col-resizer {
  position: absolute;
  top: 0;
  right: 0;
  width: 5px;
  height: 100%;
  cursor: col-resize;
  user-select: none;
  z-index: 2;
}

.col-resizer:hover,
.col-resizer:active {
  background: color-mix(in srgb, var(--accent) 35%, transparent);
}

.sheet th.pk {
  color: var(--table-pk-color);
}

.col-pk-icon {
  flex-shrink: 0;
  opacity: 0.95;
}

.sheet .rn {
  color: var(--text-secondary);
  background: var(--bg-secondary);
  position: sticky;
  left: 0;
  z-index: 2;
  text-align: right;
  min-width: 36px;
  width: 36px;
}

.sheet th.rn {
  z-index: 3;
}

.sheet tbody tr:hover td {
  background: var(--hover-bg);
}

.sheet tbody tr:hover td.rn {
  background: var(--bg-tertiary);
}

.sheet .nul {
  color: var(--text-secondary);
  font-style: italic;
}

.sheet th.sortable:hover {
  color: var(--accent);
}

.sheet th.sorted {
  color: var(--accent);
}

.sheet .sel {
  width: 28px;
  min-width: 28px;
  text-align: center;
}

.sheet tr.dirty td {
  background: color-mix(in srgb, var(--warning) 12%, transparent);
}

.sheet tr.selected td {
  background: color-mix(in srgb, var(--accent) 10%, transparent);
}

.sheet td.dirty {
  box-shadow: inset 0 -2px 0 var(--warning);
}

.sheet td.editing {
  padding: 2px 4px;
  background: var(--bg-secondary);
}

.sheet td.blob {
  font-style: italic;
  color: var(--text-secondary);
}

.cell-edit-wrap {
  display: flex;
  min-width: 100px;
}

.cell-edit-input {
  width: 100%;
  min-width: 60px;
  height: 26px;
  padding: 0 6px;
  border: 1px solid var(--accent);
  border-radius: var(--radius-sm, 6px);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--db-font-size, 13px);
  font-family: var(--db-font-family, var(--font-mono, inherit));
  box-sizing: border-box;
  outline: none;
  box-shadow: 0 0 0 2px var(--accent-bg);
}

.insert-row td {
  background: color-mix(in srgb, #48bb78 10%, transparent);
}

.insert-actions-row td {
  padding: 6px 8px;
  background: color-mix(in srgb, #48bb78 8%, transparent);
}

.pk-tag {
  background: color-mix(in srgb, var(--table-pk-color) 13%, transparent);
  color: var(--table-pk-color);
}

.pk-icon {
  flex-shrink: 0;
}

.warn-tag {
  background: color-mix(in srgb, var(--warning) 20%, transparent);
  color: var(--warning);
}

.grid-empty {
  padding: 20px;
  color: var(--text-secondary);
  font-size: 12px;
}

.err-panel {
  padding: 12px 14px;
  color: #e53e3e;
  font-size: 12px;
}
</style>

<style>
/* Teleported cell menu (not scoped) */
.db-cell-menu {
  position: fixed;
  z-index: 5000;
  min-width: 180px;
  max-width: 280px;
  padding: 4px;
  border-radius: 8px;
  border: 1px solid var(--border-color);
  background: var(--bg-primary);
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.2);
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.db-cell-menu-head {
  padding: 6px 10px 4px;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  border-bottom: 1px solid var(--border-color);
  margin-bottom: 2px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.db-cell-menu-val {
  display: block;
  margin-top: 2px;
  font-weight: 500;
  color: var(--text-primary);
  font-family: var(--db-font-family, var(--font-mono, 'Cascadia Code', 'Fira Code', Consolas, monospace));
  overflow: hidden;
  text-overflow: ellipsis;
}

.db-cell-menu button {
  text-align: left;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  padding: 7px 10px;
  border-radius: 6px;
  cursor: pointer;
}

.db-cell-menu button:hover {
  background: var(--hover-bg);
}
</style>
