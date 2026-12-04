<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import AppIcon from '../icons/AppIcon.vue'
import ToolbarDropdown from '../common/ToolbarDropdown.vue'

const props = defineProps<{
  activeTransfers: number
  followTerminalPath: boolean
  terminalLabel: string
  terminalTarget: string
  /** Parent serializes actions; expose its busy state without flashing button styles. */
  locked?: boolean
}>()

const emit = defineEmits<{
  (e: 'sync-cwd'): void
  (e: 'query-cwd'): void
  (e: 'refresh'): void
  (e: 'collapse-tree'): void
  (e: 'search'): void
  (e: 'open-transfers'): void
  (e: 'upload-folder'): void
  (e: 'directory-sync'): void
  (e: 'toggle-follow'): void
  (e: 'close'): void
}>()

const { t } = useI18n()
const moreItems = computed(() => [
  { id: 'collapse-tree', label: t('sftp.collapseOtherDirectories'), title: t('sftp.collapseToCurrent'), icon: 'list-collapse' as const },
  { id: 'upload-folder', label: t('sftp.uploadFolderAction'), title: t('sftp.uploadFolder'), icon: 'folder-up' as const },
  { id: 'directory-sync', label: t('sftp.directorySync'), disabled: props.locked, icon: 'file-diff' as const },
  { id: 'query-cwd', label: t('sftp.queryTerminalCwd'), title: t('sftp.queryTerminalIdle'), disabled: props.locked, icon: 'terminal' as const },
])
function onMoreAction(id: string) {
  if (id === 'collapse-tree') emit('collapse-tree')
  else if (id === 'upload-folder') emit('upload-folder')
  else if (id === 'directory-sync') emit('directory-sync')
  else if (id === 'query-cwd') emit('query-cwd')
}
</script>

<template>
  <div class="navigation-actions" :aria-busy="!!locked">
    <button
      type="button"
      class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm"
      :title="t('sftp.locateTerminalCwd')"
      @click="emit('sync-cwd')"
    >
      <AppIcon name="locate" size="md" />
    </button>
    <button
      type="button"
      class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm"
      :title="t('sftp.refresh')"
      @click="emit('refresh')"
    >
      <AppIcon name="refresh" size="md" />
    </button>
    <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm" :title="t('sftp.searchFiles')" @click="emit('search')">
      <AppIcon name="search" size="md" />
    </button>
    <button
      type="button"
      class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm transfer-action"
      :class="{ active: activeTransfers > 0 }"
      :title="activeTransfers > 0 ? t('sftp.transferListActive', { count: activeTransfers }) : t('sftp.transferList')"
      @click="emit('open-transfers')"
    >
      <AppIcon name="transfer" size="md" />
      <span v-if="activeTransfers > 0" class="transfer-action-badge">{{ activeTransfers > 99 ? '99+' : activeTransfers }}</span>
    </button>
    <div class="navigation-actions-spacer"></div>
    <div
      v-if="terminalLabel"
      class="sftp-binding"
      :title="t('sftp.boundTerminalDetail', { terminal: terminalTarget })"
    >
      <AppIcon name="terminal" size="xs" />
      <span>{{ terminalLabel }}</span>
    </div>
    <button
      type="button"
      class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm"
      :class="{ active: followTerminalPath }"
      :title="(followTerminalPath ? t('sftp.followOn') : t('sftp.followOff')) + (terminalLabel ? '\n' + t('sftp.boundTerminalDetail', { terminal: terminalTarget }) : '')"
      :aria-label="followTerminalPath ? t('sftp.followOn') : t('sftp.followOff')"
      :aria-pressed="followTerminalPath"
      @click="emit('toggle-follow')"
    >
      <AppIcon name="folder-sync" size="md" />
    </button>
    <ToolbarDropdown
      class="sftp-toolbar-more" :label="t('sftp.moreActions')" :items="moreItems"
      icon-only align="right" menu-class="sftp-toolbar-menu" @select="onMoreAction"
    />
    <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm ui-icon-btn-close" :title="t('sftp.closeSidebar')" @click="emit('close')">
      <AppIcon name="close" size="sm" />
    </button>
  </div>
</template>

<style scoped>
.navigation-actions {
  display: flex;
  align-items: center;
  gap: 2px;
  min-height: 28px;
  position: relative;
}

.navigation-actions-spacer {
  flex: 1;
  min-width: 4px;
}

.sftp-binding {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  min-width: 0;
  max-width: 82px;
  height: 20px;
  padding: 0 6px;
  border: 1px solid var(--border-color);
  border-radius: 999px;
  color: var(--text-secondary);
  background: var(--bg-primary);
  font-size: 10px;
  white-space: nowrap;
  overflow: hidden;
  flex-shrink: 1;
}

.sftp-binding span {
  overflow: hidden;
  text-overflow: ellipsis;
}

@container (max-width: 339px) {
  .sftp-binding { display: none; }
}

.navigation-actions .sftp-toolbar-more {
  position: static;
}

.sftp-toolbar-more :deep(.sftp-toolbar-menu) {
  width: 240px;
  min-width: min(170px, 100%);
  max-width: 100%;
  border-radius: var(--radius-lg);
}

.sftp-toolbar-more :deep(.sftp-toolbar-menu .ui-menu-item) {
  border-radius: var(--radius-sm);
}

.transfer-action {
  position: relative;
}

.transfer-action-badge {
  position: absolute;
  top: 1px;
  right: 0;
  min-width: 14px;
  height: 14px;
  padding: 0 3px;
  border-radius: 7px;
  background: var(--accent);
  color: var(--accent-foreground);
  font-size: 9px;
  font-weight: 700;
  line-height: 14px;
  display: flex;
  align-items: center;
  justify-content: center;
  box-shadow: 0 0 0 1.5px var(--bg-secondary);
  font-variant-numeric: tabular-nums;
  pointer-events: none;
}
</style>
