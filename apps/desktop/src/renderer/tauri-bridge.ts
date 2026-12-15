// BaoCut Linux/Tauri shell — M2: 渲染端的宿主桥（`window.baocut`）。
//
// 这是 Electron 预加载脚本（apps/desktop/src/preload/index.ts）的 Tauri 等价物：
// 界面只依赖 `HostBridge` 接口，本模块用 Tauri 插件 + `invoke` 把它实现。
// M2 只做「好做」的那批；`web.*`、`updates.*`、`recording.*`、`getConnection` 以桩顶住，
// 让界面能挂载渲染出来（各桩带 `TODO(M3/M4)` 标记）。
import { invoke } from '@tauri-apps/api/core';
import { open as dialogOpen, save as dialogSave } from '@tauri-apps/plugin-dialog';
import { writeFile } from '@tauri-apps/plugin-fs';
import { openPath, openUrl, revealItemInDir } from '@tauri-apps/plugin-opener';
import { isPermissionGranted, requestPermission, sendNotification } from '@tauri-apps/plugin-notification';
import type { HostBridge, PickFilesOptions, PickSavePathOptions, SaveFileOptions } from '@baocut/ui';

/** 从 userAgent 推断平台，供界面做 `!== 'web'` / `=== 'darwin'` 的分支。 */
function detectPlatform(): string {
  const ua = navigator.userAgent;
  if (/Mac/i.test(ua)) return 'darwin';
  if (/Win/i.test(ua)) return 'win32';
  return 'linux';
}

/** 拖进窗口的文件没有本地路径（Tauri 不写 `File.path`）：先尽力从 drop 事件相关路径，取不到给 ''。 */
const pathByFile = new WeakMap<File, string>();
function wireDragDrop(): void {
  window.addEventListener('drop', (event) => {
    const files = Array.from(event.dataTransfer?.files ?? []);
    // Tauri v2 拖放事件在 getCurrentWebview().onDragDropEvent；此处仅做 best-effort 兜底，
    // 主路径（pickMediaFiles/pickFiles 返回值）不依赖它。TODO(M2) 补 onDragDropEvent 相关路径。
    files.forEach((file) => {
      const candidate = (file as unknown as { path?: string }).path;
      if (candidate) pathByFile.set(file, candidate);
    });
  });
}

/** 把系统对话框返回的路径拼成「defaultName 落在 defaultDir」的建议路径，近似 Electron 的 saveDialogPath。 */
function saveDialogPath(options: PickSavePathOptions): string | undefined {
  const name = options.defaultName;
  const dir = options.defaultDir;
  if (!name && !dir) return undefined;
  if (dir && name) return `${dir.replace(/\/+$/, '')}/${name}`;
  return dir ?? name;
}

function filtersToDialog(filters?: Array<{ name: string; extensions: string[] }>): unknown {
  return filters?.map((f) => ({ name: f.name, extensions: f.extensions }));
}

export function buildTauriHost(): HostBridge {
  wireDragDrop();

  const host = {
    platform: detectPlatform(),
    supportsImageAttachments: false,
    supportsFileAttachments: false,

    // M3/M3.5: Runtime 生命周期握手。先读 `<home>/runtime.json` 并验证 pid 存活；连不上就
    // 调 `ensure_runtime` 拉起一个（复刻 Electron 的 runtime-supervisor spawn），等它写出
    // 发现信息后返回 {endpoint, token}。两者都失败时界面走「连接失败/引导」态。
    async getConnection(): Promise<{ endpoint: string; token: string }> {
      try {
        return await invoke<{ endpoint: string; token: string }>('get_connection');
      } catch {
        return await invoke<{ endpoint: string; token: string }>('ensure_runtime');
      }
    },

    pickDirectory(options?: { title?: string }): Promise<string | null> {
      return dialogOpen({ directory: true, multiple: false, title: options?.title }) as Promise<string | null>;
    },

    pickMediaFiles(): Promise<string[]> {
      return dialogOpen({
        multiple: true,
        filters: [
          { name: 'Media', extensions: ['mp4', 'mov', 'mkv', 'webm', 'mp3', 'wav', 'm4a', 'png', 'jpg', 'jpeg', 'webp', 'gif'] },
          { name: 'All files', extensions: ['*'] },
        ],
      }) as Promise<string[]>;
    },

    pickFiles(options: PickFilesOptions): Promise<string[]> {
      return dialogOpen({
        multiple: !!options.multiple,
        title: options.title,
        filters: filtersToDialog(options.filters) as never,
      }) as Promise<string[]>;
    },

    pickSavePath(options: PickSavePathOptions): Promise<string | null> {
      return dialogSave({
        title: options.title,
        defaultPath: saveDialogPath(options),
        filters: filtersToDialog(options.filters) as never,
      }) as Promise<string | null>;
    },

    async saveFile(options: SaveFileOptions): Promise<string | null> {
      const path = await dialogSave({
        title: options.title,
        defaultPath: saveDialogPath(options),
        filters: filtersToDialog(options.filters) as never,
      });
      if (!path) return null;
      await writeFile(path, options.data);
      return path;
    },

    revealPath(target: string): Promise<void> {
      return revealItemInDir(target);
    },

    openFile(target: string): Promise<string | null> {
      return openPath(target).then(() => '', () => null);
    },

    openExternal(url: string): Promise<void> {
      return openUrl(url);
    },

    pathForFile(file: File): string {
      return pathByFile.get(file) ?? (file as unknown as { path?: string }).path ?? '';
    },

    writeRecording(data: Uint8Array): Promise<string> {
      return invoke<string>('write_recording', { data: Array.from(data) });
    },

    writeImageRef(data: Uint8Array): Promise<string> {
      return invoke<string>('write_image_ref', { data: Array.from(data) });
    },

    setLocale(locale: string): void {
      void invoke('set_locale', { locale });
    },

    notifications: {
      async show(title: string, body?: string): Promise<void> {
        let granted = await isPermissionGranted();
        if (!granted) granted = (await requestPermission()) === 'granted';
        if (granted) await sendNotification({ title, body: body ?? '' });
      },
      setBadge(): void {
        // TODO(M2) 任务栏/托盘徽标；Linux 上通常无此能力，暂空。
      },
      onClick(): () => void {
        // TODO(M2) 点击通知回到主窗。
        return () => {};
      },
    },

    // TODO(M4): 每个标签页一个原生网页视图（WebContentsView）。M2 以桩顶住，让标签 UI 能渲染。
    web: {
      create(): Promise<string> {
        return Promise.resolve('tab-0');
      },
      navigate(_id: string, url: string): Promise<{ ok: boolean; url: string }> {
        return Promise.resolve({ ok: false, url });
      },
      back(): void {},
      forward(): void {},
      reload(): void {},
      find(): void {},
      stopFind(): void {},
      setViewport(): void {},
      stop(): void {},
      setZoom(): void {},
      setBounds(): void {},
      setVisible(): void {},
      destroy(): void {},
      adopt(): Promise<never> {
        return Promise.reject(new Error('M4: web.adopt not implemented'));
      },
      release(): void {},
      clearData(): Promise<void> {
        return Promise.resolve();
      },
      pickStart(): void {},
      pickStop(): void {},
      allowLocal(): Promise<boolean> {
        return Promise.resolve(false);
      },
      notesSet(): Promise<unknown> {
        return Promise.resolve({});
      },
      noteReveal(): void {},
      onShortcut(): () => void {
        return () => {};
      },
      onState(): () => void {
        return () => {};
      },
      onShowRequest(): () => void {
        return () => {};
      },
      onNewTab(): () => void {
        return () => {};
      },
      onPick(): () => void {
        return () => {};
      },
      onNoteClick(): () => void {
        return () => {};
      },
    },

    // TODO(M4): 应用自动更新（检查/下载/安装状态机）。M2 报「不支持」，界面隐藏更新入口。
    updates: {
      get(): Promise<{ state: { k: string; why?: string }; lastCheckAt: string | null; current: { version: string; build: number } }> {
        return Promise.resolve({
          state: { k: 'unsupported', why: 'dev' },
          lastCheckAt: null,
          current: { version: '0.0.0', build: 0 },
        });
      },
      configure(): void {},
      check(): Promise<unknown> {
        return Promise.resolve(null);
      },
      download(): Promise<unknown> {
        return Promise.resolve(null);
      },
      cancel(): void {},
      install(): void {},
      openDownloadPage(): void {},
      onState(): () => void {
        return () => {};
      },
      onNotice(): () => void {
        return () => {};
      },
    },

    // TODO(M4): 屏幕录制（启动器/覆盖层/控制条/摄像头浮窗 + 全局快捷键 + 托盘）。M2 空桩。
    recording: {
      openSystemSettings(): Promise<void> {
        return Promise.resolve();
      },
      configure(): void {},
      open(): void {},
      onSession(): () => void {
        return () => {};
      },
      onOpenSettings(): () => void {
        return () => {};
      },
      onShortcutFailed(): () => void {
        return () => {};
      },
    },
  };

  return host as unknown as HostBridge;
}
