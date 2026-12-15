// BaoCut Linux/Tauri shell — M2: 纯 Vite 的渲染端 web 构建配置。
//
// 与 electron-vite 的 renderer 段共用同一套插件，但把产物打进 `packages/ui/dist-tauri/`
// 供 Tauri 的 `frontendDist` 加载（见 src-tauri/tauri.conf.json）。入口是 index-tauri.html，
// 它在 main.tsx 之前先挂上 `window.baocut`（tauri-bridge.ts）。
import { resolve } from 'node:path';
import optimizeLocales from '@react-aria/optimize-locales-plugin';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import { LOCALE_TAGS } from '../../packages/protocol/src/i18n.ts';
import { lazyLocales } from '../../tools/lazy-locales.ts';
import { pdfLicenses } from '../../tools/pdf-licenses.ts';
import { s2Styles, s2StylesChunk } from '../../tools/s2-styles.ts';
import { thirdPartyNotices } from '../../tools/third-party-notices.ts';
import { checkPreviewFonts, reloadOnStateChange, shipCliCatalog, shipEditorWasm } from './electron.vite.config.ts';

const root = resolve(import.meta.dirname, '../..');

export default defineConfig({
  root: resolve(import.meta.dirname, 'src/renderer'),
  // Tauri 通过自定义 scheme 服务，用相对路径；checkPreviewFonts 也要求 './'。
  base: './',
  assetsInclude: ['**/*.wasm', '**/*.bcmap', '**/*.pfb'],
  plugins: [
    // S2 的 style 宏必须最先处理。
    ...s2Styles(),
    pdfLicenses(root),
    thirdPartyNotices(root),
    react(),
    ...lazyLocales(),
    { ...optimizeLocales.vite({ locales: Object.values(LOCALE_TAGS) }), enforce: 'pre' },
    reloadOnStateChange(),
    checkPreviewFonts(),
    shipEditorWasm(),
    shipCliCatalog(),
  ],
  build: {
    outDir: resolve(import.meta.dirname, '../../packages/ui/dist-tauri'),
    emptyOutDir: true,
    target: 'es2022',
    // CSS 照 Web 客户端一样压缩（含 source map 去掉），JS 保持不压缩，与 electron 侧一致。
    cssMinify: 'esbuild',
    rollupOptions: {
      input: {
        index: resolve(import.meta.dirname, 'src/renderer/index-tauri.html'),
      },
      output: {
        manualChunks: s2StylesChunk,
      },
    },
  },
  server: {
    port: 5173,
    strictPort: true,
  },
});
