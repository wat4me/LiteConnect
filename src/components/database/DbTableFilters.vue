<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { DbTableCriteria } from '@/domain/database/types'
import type { DbColumnFilter, DbFilterOp } from '@shared/types/database'
import { columnFilterNeedsValue, DB_COLUMN_FILTER_OPS, DB_MAX_COLUMN_FILTERS } from '@shared/dbBrowseFilters'
import AppIcon from '../icons/AppIcon.vue'

const { t } = useI18n()
const props = defineProps<{
  tabId: string
  columns: string[]
  filters?: DbColumnFilter[]
  where: string
  busy: boolean
}>()
const emit = defineEmits<{ apply: [criteria: DbTableCriteria] }>()

const open = ref(false)
const showSql = ref(false)
const whereDraft = ref('')
const draft = ref<Array<DbColumnFilter & { id: number }>>([])
const panelRef = ref<HTMLFormElement | null>(null)
const panelId = useId()
let nextFilterId = 0

const applied = computed(() => props.filters ?? [])
const count = computed(() => applied.value.length + Number(!!props.where.trim()))
const operatorLabels = computed<Record<DbFilterOp, string>>(() => ({
  eq: t('database.data.filters.operators.eq'),
  ne: t('database.data.filters.operators.ne'),
  like: t('database.data.filters.operators.like'),
  gt: t('database.data.filters.operators.gt'),
  gte: t('database.data.filters.operators.gte'),
  lt: t('database.data.filters.operators.lt'),
  lte: t('database.data.filters.operators.lte'),
  is_null: t('database.data.filters.operators.is_null'),
  is_not_null: t('database.data.filters.operators.is_not_null'),
}))
const summary = computed(() => {
  const items = applied.value.map((filter) => [
    filter.column,
    operatorLabels.value[filter.op],
    columnFilterNeedsValue(filter.op) ? JSON.stringify(filter.value ?? '') : '',
  ].filter(Boolean).join(' '))
  const predicate = props.where.trim()
  if (predicate) items.push(/^where(?:\s|$)/i.test(predicate) ? predicate : `WHERE ${predicate}`)
  return items
})
const canAdd = computed(() => props.columns.length > 0 && draft.value.length < DB_MAX_COLUMN_FILTERS)
const hasMissingColumn = computed(() => draft.value.some((filter) => !props.columns.includes(filter.column)))

watch(
  () => [props.tabId, props.filters, props.where] as const,
  ([id], previous) => {
    if (id !== previous?.[0]) {
      open.value = false
      showSql.value = !!props.where.trim()
    } else if (props.where.trim()) {
      showSql.value = true
    }
    whereDraft.value = props.where
    draft.value = applied.value.map((filter) => ({ ...filter, id: nextFilterId++ }))
  },
  { immediate: true },
)

function addFilter() {
  if (!canAdd.value) return
  draft.value.push({ id: nextFilterId++, column: props.columns[0], op: 'eq', value: '' })
  void nextTick(() => panelRef.value?.querySelectorAll<HTMLSelectElement>('.filter-column').item(draft.value.length - 1)?.focus())
}

function applyFilters() {
  if (props.busy || hasMissingColumn.value) return
  emit('apply', {
    where: whereDraft.value,
    filters: draft.value.map(({ column, op, value }) =>
      columnFilterNeedsValue(op) ? { column, op, value: value ?? '' } : { column, op }),
  })
}
</script>

<template>
  <div class="table-filters">
    <div class="filter-head">
      <button
        class="ui-btn ui-btn-sm filter-toggle"
        :class="{ 'has-filters': count || open }"
        type="button"
        :aria-expanded="open"
        :aria-controls="open ? panelId : undefined"
        @click="open = !open"
      >
        <AppIcon name="filter" size="sm" />
        {{ t('database.data.filters.toggle') }}
        <span v-if="count" class="filter-count">{{ count }}</span>
        <AppIcon name="chevron-down" size="xs" class="filter-arrow" :class="{ open }" />
      </button>
      <div v-if="count" class="applied-filters" role="group" :aria-label="t('database.data.filters.applied', { n: count })">
        <button
          v-for="(item, index) in summary.slice(0, 2)"
          :key="index"
          type="button"
          class="filter-chip"
          :title="item"
          @click="open = true"
        >{{ item }}</button>
        <button
          v-if="summary.length > 2"
          type="button"
          class="filter-chip filter-extra"
          :title="summary.slice(2).join('\n')"
          @click="open = true"
        >+{{ summary.length - 2 }}</button>
      </div>
      <div class="table-action-slot"><slot name="actions" /></div>
    </div>

    <form v-if="open" :id="panelId" ref="panelRef" class="filter-editor" :aria-label="t('database.data.filters.toggle')" @submit.prevent="applyFilters">
      <div v-if="draft.length" class="filter-conditions">
        <span v-if="draft.length + Number(!!whereDraft.trim()) > 1" class="all-conditions">
          {{ t('database.data.filters.matchAll') }}
        </span>
        <div v-for="filter in draft" :key="filter.id" class="filter-condition">
          <select v-model="filter.column" class="ui-select ui-input-sm filter-column" :aria-label="t('database.data.filters.column')" :disabled="busy">
            <option v-if="!columns.includes(filter.column)" :value="filter.column" disabled>{{ filter.column }}</option>
            <option v-for="column in columns" :key="column" :value="column">{{ column }}</option>
          </select>
          <select v-model="filter.op" class="ui-select ui-input-sm filter-operator" :aria-label="t('database.data.filters.operator')" :disabled="busy">
            <option v-for="op in DB_COLUMN_FILTER_OPS" :key="op" :value="op">{{ operatorLabels[op] }}</option>
          </select>
          <input
            v-if="columnFilterNeedsValue(filter.op)"
            v-model="filter.value"
            class="ui-input ui-input-sm filter-value"
            :aria-label="t('database.data.filters.value')"
            :placeholder="t(filter.op === 'like' ? 'database.data.filters.likePlaceholder' : 'database.data.filters.valuePlaceholder')"
            maxlength="2000"
            spellcheck="false"
            :disabled="busy"
          />
          <span v-else class="filter-value" />
          <button
            type="button"
            class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-ghost ui-icon-btn-close filter-remove"
            :aria-label="t('database.data.filters.remove')"
            :title="t('database.data.filters.remove')"
            :disabled="busy"
            @click="draft = draft.filter((item) => item.id !== filter.id)"
          ><AppIcon name="close" size="sm" /></button>
        </div>
      </div>
      <div v-if="hasMissingColumn" class="all-conditions" role="status">{{ t('database.data.filters.missingColumn') }}</div>

      <label v-if="showSql" class="filter-sql">
        <span>WHERE</span>
        <input
          v-model="whereDraft"
          class="ui-input ui-input-sm where-input"
          type="text"
          spellcheck="false"
          autocomplete="off"
          :title="t('database.data.whereFilterTitle')"
          :placeholder="t('database.data.whereFilterPlaceholder')"
          :disabled="busy"
        />
      </label>

      <div class="filter-footer">
        <button class="ui-btn ui-btn-ghost ui-btn-sm" type="button" :disabled="!canAdd || busy" @click="addFilter">
          <AppIcon name="plus" size="sm" /> {{ t('database.data.filters.add') }}
        </button>
        <button
          class="ui-btn ui-btn-ghost ui-btn-sm filter-sql-toggle"
          type="button"
          :aria-expanded="showSql"
          :disabled="busy"
          @click="showSql = !showSql"
        >
          <AppIcon name="sql" size="sm" /> {{ t('database.data.whereFilter') }}
        </button>
        <div class="filter-submit">
          <button v-if="count" type="button" class="ui-btn ui-btn-ghost ui-btn-sm" :disabled="busy" @click="emit('apply', { where: '', filters: [] })">
            {{ t('database.data.filters.clear') }}
          </button>
          <button type="submit" class="ui-btn ui-btn-primary ui-btn-sm" :disabled="busy || hasMissingColumn">
            {{ t('database.data.filters.apply') }}
          </button>
        </div>
      </div>
    </form>
  </div>
</template>

<style scoped>
.filter-head,
.applied-filters,
.filter-footer,
.filter-submit,
.filter-sql {
  display: flex;
  align-items: center;
}

.filter-head {
  gap: 8px;
  padding: 6px 10px;
  min-width: 0;
  flex-wrap: wrap;
}

.filter-toggle { flex: none; }
.filter-toggle.has-filters {
  color: var(--accent);
  border-color: color-mix(in srgb, var(--accent) 40%, var(--border-color));
  background: var(--accent-bg);
}

.filter-arrow.open { transform: rotate(180deg); }
.filter-count { font-variant-numeric: tabular-nums; }

.applied-filters {
  gap: 5px;
  flex: 1 1 110px;
  min-width: 0;
}

.filter-chip {
  display: block;
  max-width: 220px;
  min-width: 0;
  padding: 3px 7px;
  border: 1px solid var(--border-color);
  border-radius: 4px;
  background: var(--bg-primary);
  color: var(--text-secondary);
  font: inherit;
  font-size: var(--font-caption);
  text-overflow: ellipsis;
  overflow: hidden;
  white-space: nowrap;
  cursor: pointer;
}

.filter-chip:hover { color: var(--text-primary); }
.filter-extra { flex: none; }
.table-action-slot { margin-inline-start: auto; min-width: 0; }

.filter-editor {
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding: 8px 10px;
  border-top: 1px solid var(--border-color);
  background: var(--bg-primary);
}

.filter-conditions {
  display: grid;
  gap: 6px;
  max-height: 160px;
  overflow-y: auto;
}

.all-conditions { color: var(--text-secondary); font-size: var(--font-caption); }

.filter-condition {
  display: grid;
  grid-template-columns: minmax(80px, 1fr) minmax(82px, .72fr) minmax(90px, 2fr) auto;
  gap: 6px;
  align-items: center;
}

.filter-condition :is(input, select),
.filter-sql input {
  width: 100%;
  min-width: 0;
}

.filter-sql { gap: 8px; }
.filter-sql > span,
.filter-sql input { font-family: var(--font-mono); }

.filter-footer {
  flex-wrap: wrap;
  gap: 5px;
}

.filter-submit {
  margin-inline-start: auto;
  gap: 5px;
}

@container db-table (max-width: 490px) {
  .applied-filters {
    order: 1;
    flex-basis: 100%;
  }

  .filter-head,
  .filter-editor {
    padding-inline: 7px;
  }
}
</style>
