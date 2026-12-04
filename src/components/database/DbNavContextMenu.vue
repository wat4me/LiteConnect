<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import AppIcon, { type AppIconName } from '../icons/AppIcon.vue'
import type { DbNavAction, NavMenu } from '@/domain/database/types'
import { fitFixedElement } from '@/utils/shared/popupPosition'
import { useOutsideDismiss } from '@/composables/shared/useOutsideDismiss'
import { isProtectedDropTarget, tableDropTarget } from '@shared/dbDropTarget'
import type { DbEngine } from '@shared/types/database'

const { t } = useI18n()

const props = defineProps<{
  menu: NavMenu
  isConnActive: (id: string) => boolean
  scriptBusy: boolean
  exportBusy: boolean
  dropBusy: boolean
  defaultQueryDatabaseOf: (id: string) => string | undefined
  defaultQueryDatabaseBusy: boolean
  engineOf: (id: string) => DbEngine
}>()

const emit = defineEmits<{
  dismiss: [restoreFocus: boolean]
  action: [action: DbNavAction]
}>()

type MenuItem = {
  action: DbNavAction
  label: string
  icon: AppIconName
  tone?: 'primary' | 'danger'
  disabled?: boolean
}

const menuRef = ref<HTMLElement | null>(null)
const position = ref({ left: props.menu.x, top: props.menu.y })
const menuTitle = computed(() => {
  const menu = props.menu
  if (menu.kind === 'conn') return menu.conn.name
  if (menu.kind === 'table') return `${menu.database} · ${menu.table.name}`
  return menu.database
})
const groups = computed<MenuItem[][]>(() => {
  const menu = props.menu
  if (menu.kind === 'conn') {
    const online = props.isConnActive(menu.conn.id)
    return [
      online
        ? [
            { action: 'newQuery', icon: 'sql', label: t('database.menu.newQuery'), tone: 'primary' },
            { action: 'createDatabase', icon: 'plus', label: t(menu.conn.engine === 'oracle' ? 'database.menu.createSchemaOracle' : 'database.menu.createDatabase') },
          ]
        : [{ action: 'connect', icon: 'plug', label: t('database.menu.connectExpand'), tone: 'primary' }],
      ...(online ? [[
        { action: 'connect', icon: 'plug', label: t('database.menu.activateConnection') },
        { action: 'refreshDatabases', icon: 'refresh', label: t('database.menu.refreshDatabases') },
        ...(props.defaultQueryDatabaseOf(menu.conn.id) ? [{
          action: 'clearDefaultQueryDatabase',
          icon: 'pin-fill',
          label: t('database.menu.clearDefaultQueryDatabase'),
          disabled: props.defaultQueryDatabaseBusy || props.dropBusy,
        } satisfies MenuItem] : []),
        { action: 'disconnect', icon: 'unplug', label: t('database.menu.disconnect') },
      ] satisfies MenuItem[]] : []),
      [
        { action: 'editConnection', icon: 'edit', label: t('database.menu.editConnection') },
        { action: 'duplicateConnection', icon: 'copy', label: t('database.menu.duplicateConnection') },
        { action: 'copyHost', icon: 'server', label: t('database.menu.copyHost') },
      ],
      [{ action: 'deleteConnection', icon: 'delete', label: t('database.menu.deleteConnection'), tone: 'danger' }],
    ]
  }
  const engine = props.engineOf(menu.connectionId)
  if (menu.kind === 'db') {
    const canDrop = !isProtectedDropTarget(engine, { kind: 'database', database: menu.database })
    const isDefault = props.defaultQueryDatabaseOf(menu.connectionId) === menu.database
    return [
      [
        { action: 'newQuery', icon: 'sql', label: t('database.menu.newQuery'), tone: 'primary' },
        { action: 'createTableSql', icon: 'file-code', label: t('database.menu.createTableSql') },
        { action: 'runSqlFile', icon: 'file-terminal', label: t('database.importSql'), disabled: props.scriptBusy },
        { action: 'exportDatabaseCsv', icon: 'download', label: t('database.menu.exportDatabaseCsv'), disabled: props.exportBusy },
        ...(engine === 'mysql' ? [{ action: 'exportDatabaseSql', icon: 'file-code', label: t('database.menu.exportDatabaseSql'), disabled: props.exportBusy } satisfies MenuItem] : []),
      ],
      [
        {
          action: isDefault ? 'clearDefaultQueryDatabase' : 'setDefaultQueryDatabase',
          icon: isDefault ? 'pin-fill' : 'pin',
          label: t(isDefault ? 'database.menu.clearDefaultQueryDatabase' : 'database.menu.setDefaultQueryDatabase'),
          disabled: props.defaultQueryDatabaseBusy || props.dropBusy,
        },
        { action: 'refreshTables', icon: 'refresh', label: t('database.menu.refreshTables') },
        { action: 'copyDbName', icon: 'copy', label: t('database.menu.copyDbName') },
      ],
      ...(canDrop ? [[{ action: 'dropDatabase', icon: 'delete', label: t('database.menu.dropDatabase'), tone: 'danger', disabled: props.dropBusy || props.defaultQueryDatabaseBusy } satisfies MenuItem]] : []),
    ]
  }
  const target = tableDropTarget(engine, menu.database, menu.table)
  return [
    [
      { action: 'viewData', icon: 'table', label: t('database.menu.viewData'), tone: 'primary' },
      { action: 'viewStructure', icon: 'schema', label: t('database.menu.viewStructure') },
      { action: 'exportCsv', icon: 'download', label: t('database.menu.exportCsv'), disabled: props.exportBusy },
    ],
    [
      { action: 'selectRows', icon: 'sql', label: t('database.menu.selectRows') },
      { action: 'countRows', icon: 'list', label: t('database.menu.countRows') },
      { action: 'describeColumns', icon: 'columns', label: t('database.menu.describeColumns') },
    ],
    [
      { action: 'copyTableName', icon: 'copy', label: t('database.menu.copyTableName') },
      { action: 'copyQualified', icon: 'copy', label: t('database.menu.copyQualified') },
      { action: 'copySelect', icon: 'copy', label: t('database.menu.copySelect') },
      ...(menu.table.type === 'table'
        ? [{ action: 'copyCreateTable', icon: 'copy', label: t('database.menu.copyCreateTable') } satisfies MenuItem]
        : []),
    ],
    ...(target && !isProtectedDropTarget(engine, target)
      ? [[{ action: 'dropTable', icon: 'delete', label: t('database.menu.dropTable'), tone: 'danger', disabled: props.dropBusy } satisfies MenuItem]]
      : []),
  ]
})

function enabledItems() {
  return Array.from(menuRef.value?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])
}

function onMenuKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.preventDefault()
    emit('dismiss', true)
    return
  }
  if (event.key === 'Tab') {
    emit('dismiss', false)
    return
  }
  const items = enabledItems()
  if (!items.length) return
  const index = items.findIndex((item) => item === document.activeElement)
  let next: number
  if (event.key === 'ArrowDown') next = (index + 1) % items.length
  else if (event.key === 'ArrowUp') next = (index <= 0 ? items.length : index) - 1
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = items.length - 1
  else return
  event.preventDefault()
  items[next]?.focus()
}

useOutsideDismiss(
  () => true,
  (event) => emit('dismiss', !!event),
  () => [menuRef.value],
)

watch(() => props.menu, async (menu) => {
  await nextTick()
  const element = menuRef.value
  if (!element || props.menu !== menu) return
  position.value = fitFixedElement(element, { x: menu.x, y: menu.y })
  enabledItems()[0]?.focus({ preventScroll: true })
}, { immediate: true })
</script>

<template>
  <Teleport to="body">
    <div
      ref="menuRef"
      class="ui-menu db-context-menu"
      role="menu"
      :aria-label="menuTitle"
      :style="{ left: position.left + 'px', top: position.top + 'px' }"
      @click.stop
      @contextmenu.prevent
      @keydown.stop="onMenuKeydown"
    >
      <div class="ui-menu-title menu-target" :title="menuTitle">{{ menuTitle }}</div>
      <template v-for="(group, index) in groups" :key="group[0]?.action">
        <div v-if="index" class="ui-menu-sep" role="separator" />
        <button
          v-for="item in group"
          :key="item.action"
          type="button"
          class="ui-menu-item"
          :class="item.tone"
          role="menuitem"
          tabindex="-1"
          :disabled="item.disabled"
          :title="item.label"
          @click="emit('action', item.action)"
        >
          <AppIcon :name="item.icon" size="sm" aria-hidden="true" />
          <span>{{ item.label }}</span>
        </button>
      </template>
    </div>
  </Teleport>
</template>

<style scoped>
.db-context-menu {
  min-width: min(208px, calc(100vw - 16px));
  max-width: min(300px, calc(100vw - 16px));
}

.menu-target,
.ui-menu-item > span {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.ui-menu-item:focus-visible {
  outline: 1px solid var(--accent);
  outline-offset: -1px;
  background: var(--accent-bg);
}

.ui-menu-item.danger:focus-visible {
  outline-color: var(--danger);
  background: color-mix(in srgb, var(--danger) 12%, transparent);
}
</style>
