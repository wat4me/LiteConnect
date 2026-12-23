import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import { resolve } from 'path'

/**
 * Pure Web/Tauri Vite config without `vite-plugin-electron`.
 *
 * Keeps an isolated `cacheDir` and excludes `rust/` and `electron/` from file watching
 * and dependency crawling so cold start stays fast (~1-2s instead of crawling target/).
 */
export default defineConfig({
  base: './',
  cacheDir: '.vite-tauri-cache',
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ['**/rust/**', '**/electron/**', '**/dist/**', '**/dist-electron/**'],
    },
    warmup: {
      clientFiles: ['./src/main.ts', './src/App.vue', './src/views/ConnectionsView.vue'],
    },
  },
  optimizeDeps: {
    entries: ['index.html'],
    holdUntilCrawlEnd: false,
    exclude: [
      'electron',
      'ssh2',
      'mysql2',
      'pg',
      'oracledb',
      'web-tree-sitter',
    ],
  },
  build: {
    outDir: 'rust/apps/tauri-app/dist-vue',
    emptyOutDir: true,
  },
  plugins: [vue()],
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src'),
      '@shared': resolve(__dirname, 'shared'),
    },
  },
})
