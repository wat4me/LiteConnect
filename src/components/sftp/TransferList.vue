<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import type { TransferItem } from '../../env.d.ts'
import { formatBytes } from '@shared/formatBytes'
import { canResumeTransfer, formatSpeed } from '../../composables/sftp/useTransfers'
import AppIcon from '../icons/AppIcon.vue'

const { t } = useI18n()

defineProps<{
  transfers: [string, TransferItem][]
  direction: 'download' | 'upload'
  emptyText: string
  getSpeed?: (id: string) => number
  /** `stacked` puts progress and actions under the file name, for narrow hosts such as the AI chat. */
  layout?: 'row' | 'stacked'
}>()

const emit = defineEmits<{
  (e: 'cancel', id: string): void
  (e: 'remove', id: string): void
  (e: 'openFolder', localPath: string): void
  (e: 'resume', id: string): void
}>()

function getProgress(item: TransferItem): number {
  if (item.phase === 'preparing' && item.totalDirs) {
    return Math.min(100, Math.round((item.preparedDirs ?? 0) / item.totalDirs * 100))
  }
  return item.total ? Math.min(100, Math.round(item.transferred / item.total * 100)) : 0
}
</script>

<template>
  <div v-if="transfers.length === 0" class="sidebar-empty" style="margin-top:40px">
    {{ emptyText }}
  </div>
  <div class="transfer-list" :class="{ stacked: layout === 'stacked' }">
    <div
      v-for="[id, item] in transfers"
      :key="id"
      class="transfer-item"
      :class="{
        'transfer-completed': item.status === 'completed',
        'transfer-error': item.status === 'error',
        'transfer-skipped': item.status === 'skipped',
        'transfer-partial': item.status === 'partial',
      }"
      @click="item.status === 'completed' && direction === 'download' ? emit('openFolder', item.localPath) : undefined"
    >
      <div class="transfer-info">
        <AppIcon v-if="item.status === 'completed'" name="check" size="xs" class="transfer-done-icon" />
        <AppIcon v-else-if="item.status === 'skipped'" name="skip" size="xs" class="transfer-skip-icon" />
        <AppIcon v-else-if="item.status === 'uploading'" name="upload" size="xs" class="transfer-direction-icon" />
        <AppIcon v-else name="download" size="xs" class="transfer-file-icon" />
        <div class="transfer-text">
          <span class="transfer-name" :title="item.localPath">{{ item.fileName }}</span>
          <span v-if="item.status === 'downloading' || item.status === 'uploading'" class="transfer-detail">
            <template v-if="item.waitingForConflict">{{ t('sftp.transferWaitingConflict') }}</template>
            <template v-else-if="item.phase === 'scanning'">{{ item.totalFiles ? t('sftp.transferScanningCount', { count: item.totalFiles }) : t('sftp.transferScanning') }}</template>
            <template v-else-if="item.phase === 'preparing'">
              {{ t('sftp.transferPreparingDirs', { done: item.preparedDirs ?? 0, total: item.totalDirs ?? 0 }) }}
            </template>
            <template v-else-if="direction === 'download' && id.includes('-r-') && !item.total">{{ t('sftp.resumeChecking') }}</template>
            <template v-else>{{ formatBytes(item.transferred) }} / {{ formatBytes(item.total) }}</template>
            <span v-if="!item.waitingForConflict && item.phase !== 'scanning' && item.phase !== 'preparing' && getSpeed && getSpeed(id) > 0" class="transfer-speed">· {{ formatSpeed(getSpeed(id)) }}</span>
            <span
              v-if="item.phase !== 'scanning' && item.phase !== 'preparing' && item.totalFiles != null && item.totalFiles > 0"
              class="transfer-files"
            >· {{ item.completedFiles ?? 0 }}/{{ item.totalFiles }}<span v-if="(item.failedFiles ?? 0) > 0" class="transfer-failed-count"> · <AppIcon name="alert-circle" size="xs" />{{ item.failedFiles }}</span></span>
          </span>
          <span v-else-if="item.status === 'completed'" class="transfer-detail transfer-detail-ok">
            {{ direction === 'download' ? t('sftp.transferDoneDownload') : t('sftp.transferDoneUpload') }}
          </span>
          <span v-else-if="item.status === 'partial'" class="transfer-detail transfer-detail-partial">
            {{ t('sftp.transferPartial', {
              ok: item.completedFiles ?? 0,
              failed: item.failedFiles ?? 0,
            }) }}
          </span>
          <span v-else-if="item.status === 'skipped'" class="transfer-detail transfer-detail-skip">
            {{ t('sftp.transferSkipped') }}
          </span>
          <span v-else class="transfer-detail transfer-detail-err" :title="item.error">
            {{ item.error || t('sftp.transferError') }}
          </span>
        </div>
      </div>
      <div v-if="item.status === 'downloading' || item.status === 'uploading'" class="transfer-progress-col">
        <span class="transfer-percent">{{ item.phase === 'scanning' ? '…' : `${getProgress(item)}%` }}</span>
        <div class="transfer-progress-bar" :class="{ indeterminate: item.phase === 'scanning' }">
          <div
            class="transfer-progress-fill"
            :style="item.phase === 'scanning' ? undefined : { width: getProgress(item) + '%' }"
          ></div>
        </div>
      </div>
      <button
        v-if="item.status === 'completed' && direction === 'download'"
        type="button"
        class="transfer-action transfer-open-folder ui-icon-btn ui-icon-btn-sm"
        :title="t('sftp.openLocalFolder')"
        :aria-label="t('sftp.openLocalFolder')"
        @click.stop="emit('openFolder', item.localPath)"
      ><AppIcon name="folder" size="xs" /></button>
      <button
        v-if="item.status === 'downloading' || item.status === 'uploading'"
        class="transfer-action ui-icon-btn ui-icon-btn-sm ui-icon-btn-close"
        @click.stop="emit('cancel', id)"
        :title="t('sftp.cancel')"
      >
        <AppIcon name="close" size="xs" />
      </button>
      <button
        v-if="canResumeTransfer(item)"
        class="transfer-action resume ui-btn ui-btn-xs ui-btn-ghost"
        @click.stop="emit('resume', id)"
        :title="t(direction === 'upload' ? 'sftp.retryUploadTip' : 'sftp.resumeCheck')"
      >
        {{ t(direction === 'upload' ? 'sftp.retryUpload' : 'sftp.resumeShort') }}
      </button>
      <button
        v-if="item.status === 'error' || item.status === 'skipped' || item.status === 'partial'"
        class="transfer-action ui-icon-btn ui-icon-btn-sm ui-icon-btn-close"
        @click.stop="emit('remove', id)"
        :title="t('sftp.remove')"
      >
        <AppIcon name="close" size="xs" />
      </button>
    </div>
  </div>
</template>

<style scoped>
.sidebar-empty {
  padding: 20px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 12px;
}

.transfer-list {
  flex: 1;
  overflow-y: auto;
  padding: 4px 0;
}

.transfer-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  transition: background 0.15s;
}

.transfer-item:hover {
  background: var(--hover-bg);
}

.transfer-completed {
  cursor: pointer;
}

.transfer-info {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: flex-start;
  gap: 6px;
}

.transfer-info > svg {
  width: 14px;
  height: 14px;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.transfer-file-icon {
  flex-shrink: 0;
  color: var(--text-secondary);
  margin-top: 1px;
}

.transfer-direction-icon {
  flex-shrink: 0;
  color: var(--accent);
  margin-top: 1px;
}

.transfer-done-icon {
  flex-shrink: 0;
  color: var(--success);
  margin-top: 1px;
}

.transfer-skip-icon {
  flex-shrink: 0;
  color: var(--text-secondary);
  margin-top: 1px;
}

.transfer-text {
  display: flex;
  flex-direction: column;
  gap: 1px;
  min-width: 0;
}

.transfer-name {
  font-size: 11px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.transfer-detail {
  font-size: 10px;
  color: var(--text-secondary);
}

.transfer-speed {
  color: var(--accent);
  font-weight: 600;
}

.transfer-files {
  color: var(--text-secondary);
}

.transfer-failed-count {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  color: var(--danger);
}

.transfer-detail-ok {
  color: var(--success);
}

.transfer-detail-skip {
  color: var(--text-secondary);
}

.transfer-detail-partial {
  color: var(--warning);
}

.transfer-partial .transfer-name {
  color: var(--warning);
}

.transfer-detail-err {
  color: var(--danger);
}

.transfer-progress-col {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}

.transfer-percent {
  font-size: 10px;
  color: var(--text-secondary);
  min-width: 30px;
  text-align: right;
  font-variant-numeric: tabular-nums;
}

.transfer-progress-bar {
  width: 50px;
  height: 4px;
  background: var(--bg-tertiary);
  border-radius: 2px;
  overflow: hidden;
}

.transfer-progress-fill {
  height: 100%;
  background: var(--accent);
  border-radius: 2px;
  transition: width 0.3s ease-out;
}

.transfer-progress-bar.indeterminate .transfer-progress-fill {
  width: 38%;
  animation: transfer-indeterminate 1.15s ease-in-out infinite;
}

@keyframes transfer-indeterminate {
  0% { transform: translateX(-110%); }
  100% { transform: translateX(290%); }
}

.transfer-action {
  flex-shrink: 0;
}

.transfer-action svg {
  width: 12px;
  height: 12px;
}

.transfer-list.stacked {
  overflow: visible;
}

.transfer-list.stacked .transfer-item {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  padding-inline: 2px;
}

.transfer-list.stacked .transfer-detail {
  overflow-wrap: anywhere;
}

.transfer-list.stacked .transfer-info {
  grid-column: 1 / -1;
}

.transfer-list.stacked .transfer-progress-col {
  grid-column: 1;
  justify-self: end;
}

.transfer-list.stacked .transfer-action {
  grid-column: 2;
  justify-self: end;
}
</style>
