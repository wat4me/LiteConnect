<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import type { DbDropStatus } from '@/domain/database/types'
import AppIcon from '../icons/AppIcon.vue'

const props = defineProps<{ status: DbDropStatus }>()
const emit = defineEmits<{ dismiss: [] }>()
const { t } = useI18n()

const busy = computed(() => props.status.state === 'running' || props.status.state === 'refreshing')
const title = computed(() => {
  switch (props.status.state) {
    case 'running':
      return t(props.status.kind === 'database' ? 'database.drop.runningDatabase' : 'database.drop.runningTable')
    case 'refreshing':
      return t('database.drop.refreshing')
    case 'completed':
      return t('database.drop.completed')
    case 'failed':
      return t('database.drop.failed')
  }
})
</script>

<template>
  <div class="drop-status" :data-state="status.state">
    <span v-if="busy" class="drop-spinner" aria-hidden="true" />
    <AppIcon v-else :name="status.state === 'failed' ? 'alert-circle' : 'circle-check'" class="drop-status-icon" size="md" aria-hidden="true" />
    <div class="drop-status-content" role="status" aria-atomic="true">
      <div class="drop-status-heading">
        <strong>{{ title }}</strong>
        <span class="drop-status-target" :title="`${status.connectionName} · ${status.object}`">
          {{ status.connectionName }} · <code>{{ status.object }}</code>
        </span>
      </div>
      <div v-if="status.detail" class="drop-status-detail" tabindex="0">{{ status.detail }}</div>
    </div>
    <div v-if="busy" class="drop-progress" role="progressbar" :aria-label="title" />
    <button
      v-else
      type="button"
      class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-ghost"
      :title="t('common.close')"
      :aria-label="t('common.close')"
      @click="emit('dismiss')"
    >
      <AppIcon name="close" size="xs" />
    </button>
  </div>
</template>

<style scoped>
.drop-status {
  --drop-color: var(--accent);
  position: relative;
  display: flex;
  flex-shrink: 0;
  align-items: flex-start;
  gap: 9px;
  padding: 8px 12px;
  border-bottom: 1px solid color-mix(in srgb, var(--drop-color) 27%, var(--border-color));
  background: color-mix(in srgb, var(--drop-color) 8%, var(--bg-secondary));
}

.drop-status[data-state='completed'] { --drop-color: var(--success); }
.drop-status[data-state='failed'] { --drop-color: var(--danger); }

.drop-status-icon,
.drop-spinner {
  flex-shrink: 0;
  margin-top: 3px;
  color: var(--drop-color);
}

.drop-spinner {
  width: var(--icon-md);
  height: var(--icon-md);
  border: 2px solid color-mix(in srgb, currentColor 25%, transparent);
  border-block-start-color: currentColor;
  border-radius: 50%;
  animation: drop-spin .8s linear infinite;
}

.drop-status-content { flex: 1; min-width: 0; }

.drop-status-heading {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 3px 10px;
  min-height: var(--icon-btn-sm);
  line-height: var(--icon-btn-sm);
  font-size: var(--font-ui-sm);
}

.drop-status-target {
  color: var(--text-secondary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.drop-status-detail {
  max-height: min(8em, 24vh);
  overflow: auto;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
  font-size: var(--font-ui-sm);
  color: var(--text-secondary);
}

.drop-progress {
  position: absolute;
  inset: auto 0 0;
  height: 2px;
  overflow: hidden;
  background: color-mix(in srgb, var(--drop-color) 17%, transparent);
}

.drop-progress::after {
  content: '';
  display: block;
  width: 26%;
  height: 100%;
  background: var(--drop-color);
  animation: drop-sweep 1.7s ease-in-out infinite;
}

@keyframes drop-spin {
  to { transform: rotate(360deg); }
}

@keyframes drop-sweep {
  from { transform: translateX(-100%); }
  to { transform: translateX(385%); }
}

@media (prefers-reduced-motion: reduce) {
  .drop-spinner,
  .drop-progress::after { animation: none; }
}
</style>
