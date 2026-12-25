import { installTauriBridgeIfNeeded } from './runtime/tauriBridge'
installTauriBridgeIfNeeded()

import { createApp } from 'vue'
import { ElMessage } from 'element-plus/es/components/message/index'
import { ElTooltip } from 'element-plus/es/components/tooltip/index'

// On-demand component styles (replaces ~200KB element-plus/dist/index.css)
import 'element-plus/es/components/base/style/css'
import 'element-plus/es/components/message/style/css'
import 'element-plus/es/components/tooltip/style/css'

import App from './App.vue'
import './styles/main.css'
import './styles/settings.css'
import i18n, { initLocaleFromStorage, listenForLocaleChanges, reconcileStoredLocale } from './i18n'
import { migrateDurableLocalStorage, migrateLegacyLocalStorage } from '@/utils/shared/legacyStorageMigrate'
import { setScratchDirs } from '@/composables/sftp/useDragDrop'
import { recordRendererTiming } from '@/composables/app/rendererPerformance'

migrateLegacyLocalStorage()
initLocaleFromStorage()

async function mountRenderer(): Promise<void> {
  listenForLocaleChanges()
  await Promise.all([migrateDurableLocalStorage(), reconcileStoredLocale()])

  // Teach the drop handler where this machine's scratch directory lives, so files
  // unpacked there by an archive viewer (dragged out of a .zip/.rar) can be
  // refused instead of uploaded as copies. Resolved in the main process; failure
  // just leaves the screening off rather than breaking app startup.
  void window.LiteConnect?.getTempDir?.()
    .then((dir) => { if (dir) setScratchDirs([dir]) })
    .catch(() => {})

  const app = createApp(App)
  app.use(i18n)

  // Register Element Plus components globally
  app.component('ElTooltip', ElTooltip)

  // Make Element Plus toast available globally
  app.config.globalProperties.$message = ElMessage

  app.config.errorHandler = (err, _instance, info) => {
    console.error('[Vue Error]', err, info)
  }

  app.mount('#app')
  recordRendererTiming('renderer-mounted', performance.now())
}

window.addEventListener('error', (event) => {
  console.error('[Unhandled Error]', event.error || event.message)
})

window.addEventListener('unhandledrejection', (event) => {
  console.error('[Unhandled Promise]', event.reason)
})

void mountRenderer()
