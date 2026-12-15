// BaoCut Linux/Tauri shell — M2: 在 `main.tsx` 之前把宿主桥挂上 `window.baocut`。
//
// `index-tauri.html` 里本模块排在前：模块脚本按文档顺序执行，所以这里先跑完，
// `<App host={window.baocut}>` 才拿得到桥。渲染端其余代码与 Electron 版完全同源。
import type { HostBridge } from '@baocut/ui';
import { buildTauriHost } from './tauri-bridge.ts';

const windowWithBridge = window as unknown as { baocut: HostBridge };
windowWithBridge.baocut = buildTauriHost();
