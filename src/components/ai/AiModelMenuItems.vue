<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import type { AiOpenAiProtocol } from '@shared/types/ai'
import type { AiModelMenuGroup } from '@/composables/ai/useAiSidebarModelMenu'
import AppIcon from '../icons/AppIcon.vue'

defineProps<{
  groups: AiModelMenuGroup[]
  providerApi?: AiOpenAiProtocol
  conversationApi?: AiOpenAiProtocol
  apiBusy?: boolean
}>()

const emit = defineEmits<{
  model: [providerId: string, model: string]
  api: [protocol: AiOpenAiProtocol | null]
}>()
const { t } = useI18n()
const apiOptions: { value: AiOpenAiProtocol | null; label: string }[] = [
  { value: null, label: 'ai.conversationApiDefault' },
  { value: 'openai', label: 'ai.protocolOpenai' },
  { value: 'openai-responses', label: 'ai.protocolResponses' },
]
</script>

<template>
  <div v-if="providerApi" class="model-switcher-group" role="group" :aria-label="t('ai.conversationApiMode')">
    <div class="model-switcher-group-title">{{ t('ai.conversationApiMode') }}</div>
    <button
      v-for="option in apiOptions"
      :key="option.label"
      type="button"
      class="model-switcher-item"
      role="menuitemradio"
      :disabled="apiBusy"
      :aria-checked="(conversationApi ?? null) === option.value"
      :class="{ active: (conversationApi ?? null) === option.value }"
      @click="emit('api', option.value)"
    >
      <span class="model-option-label">
        {{ t(option.label) }}
        <small v-if="option.value === null">{{ t(providerApi === 'openai-responses' ? 'ai.protocolResponses' : 'ai.protocolOpenai') }}</small>
      </span>
      <AppIcon v-if="(conversationApi ?? null) === option.value" name="check" size="sm" />
    </button>
  </div>
  <div v-for="group in groups" :key="group.providerId" class="model-switcher-group" role="group" :aria-label="group.providerName">
    <div class="model-switcher-group-title">{{ group.providerName }}</div>
    <button
      v-for="item in group.models"
      :key="item.model"
      type="button"
      class="model-switcher-item"
      role="menuitemradio"
      :aria-checked="item.active"
      :class="{ active: item.active }"
      @click="emit('model', group.providerId, item.model)"
    >
      <span class="model-option-label">{{ item.label }}<small v-if="item.label !== item.model">{{ item.model }}</small></span>
      <AppIcon v-if="item.active" name="check" size="sm" />
    </button>
  </div>
</template>

<style scoped>
.model-switcher-group + .model-switcher-group {
  margin-top: 4px;
  padding-top: 4px;
  border-top: 1px solid var(--border-color);
}

.model-switcher-group-title {
  padding: 4px 6px;
  font-size: var(--font-caption);
  font-weight: 700;
  color: var(--text-secondary);
}

.model-switcher-item {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
  padding: 6px 8px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-primary);
  font-size: var(--font-ui-sm);
  font-family: var(--font-mono, 'Cascadia Code', 'Fira Code', Consolas, monospace);
  cursor: pointer;
  text-align: left;
}

.model-switcher-item:not(:disabled):hover,
.model-switcher-item:focus-visible { background: var(--hover-bg); }
.model-switcher-item:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
.model-switcher-item.active { background: var(--tab-selected-surface); }
.model-switcher-item:disabled { opacity: 0.55; cursor: default; }
.model-option-label { overflow-wrap: anywhere; min-width: 0; }
.model-option-label small { display: block; color: var(--text-secondary); font-size: var(--font-caption); margin-top: 3px; }
</style>
