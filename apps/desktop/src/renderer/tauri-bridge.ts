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
import { check as updaterCheck, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';
import type {
  AppUpdateInfo,
  AppUpdateNotice,
  AppUpdatePrefs,
  AppUpdateSnapshot,
  AppUpdateState,
  HostBridge,
  PickFilesOptions,
  PickSavePathOptions,
  SaveFileOptions,
  UpdatesHost,
} from '@baocut/ui';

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

// M4a: 应用自动更新（架构设计 §2.6、设计稿 §17.7）。
// Electron 的状态机在 apps/desktop/src/main/app-update-rules.ts；这里在渲染端用官方
// `tauri-plugin-updater` 复刻：检查 → 有新版本 → 后台下载（100% 后是校验段）→ 就位 → 重启安装。
// 下载完成从不自动重启；`install()` 才起换包（Tauri 在 Linux 上装完要重启应用才生效）。
// fork 没有更新源时 `check()` 会失败并进 error 态，界面据 `failure: 'check'` 出文案。
const RELEASES_URL = 'https://github.com/mkafw/baocut/releases';

function buildUpdates(): UpdatesHost {
  // 当前运行版本（渲染端拿不到 build 号，先填 0；版本在首次 get() 时从 app 取）。
  const current = { version: '0.0.0', build: 0 };
  let state: AppUpdateState = { k: 'idle' };
  let lastCheckAt: number | null = null;
  let pending: Update | null = null;
  let pendingInfo: AppUpdateInfo | null = null;
  const stateListeners = new Set<(s: AppUpdateSnapshot) => void>();
  const noticeListeners = new Set<(n: AppUpdateNotice) => void>();

  const snapshot = (): AppUpdateSnapshot => ({ state, lastCheckAt, current });
  const setState = (next: AppUpdateState): void => {
    state = next;
    for (const l of stateListeners) l(snapshot());
  };

  const infoOf = (u: Update): AppUpdateInfo => {
    const raw = (u.rawJson ?? {}) as Record<string, unknown>;
    return {
      version: u.version,
      build: Number(raw.build ?? 0),
      date: u.date ?? '',
      minimumSystemVersion: (raw.minimumSystemVersion as string | null) ?? null,
      notes: u.body ?? '',
      notesLocalized: (raw.notesLocalized as Record<string, string>) ?? {},
      format: (raw.format as AppUpdateInfo['format']) ?? 'zip',
      url: (raw.url as string) ?? '',
      size: Number(raw.size ?? 0),
      sha256: (raw.sha256 as string) ?? '',
    };
  };

  const host: UpdatesHost = {
    async get() {
      if (current.version === '0.0.0') {
        try {
          current.version = await getVersion();
        } catch {
          // 拿不到就用占位；不影响更新流程。
        }
      }
      return snapshot();
    },

    // 自动检查偏好由 Runtime 持有；无更新源时主进程不做自动检查，这里只记下配置。
    configure(_prefs: AppUpdatePrefs): void {},

    async check(): Promise<void> {
      setState({ k: 'checking' });
      try {
        const update = await updaterCheck();
        lastCheckAt = Math.floor(Date.now() / 1000);
        if (!update) {
          setState({ k: 'upToDate' });
          return;
        }
        pending = update;
        pendingInfo = infoOf(update);
        setState({ k: 'available', info: pendingInfo });
      } catch {
        lastCheckAt = Math.floor(Date.now() / 1000);
        setState({ k: 'error', failure: 'check', info: null });
      }
    },

    async download(): Promise<void> {
      if (!pending || !pendingInfo) return;
      let contentLength: number | null = null;
      let downloaded = 0;
      setState({ k: 'downloading', info: pendingInfo, pct: 0 });
      try {
        await pending.download((event) => {
          if (event.event === 'Started') {
            contentLength = event.data.contentLength ?? null;
            downloaded = 0;
            setState({ k: 'downloading', info: pendingInfo, pct: 0 });
          } else if (event.event === 'Progress') {
            downloaded += event.data.chunkLength;
            const pct = contentLength ? Math.min(100, Math.round((downloaded / contentLength) * 100)) : 0;
            setState({ k: 'downloading', info: pendingInfo, pct });
          } else if (event.event === 'Finished') {
            setState({ k: 'ready', info: pendingInfo, path: '' });
          }
        });
      } catch {
        setState({ k: 'error', failure: 'download', info: pendingInfo });
      }
    },

    async cancel(): Promise<void> {
      if (pending) {
        await pending.close().catch(() => {});
        pending = null;
      }
      if (pendingInfo) setState({ k: 'available', info: pendingInfo });
    },

    async install(): Promise<void> {
      if (!pending || !pendingInfo) return;
      setState({ k: 'installing', info: pendingInfo });
      try {
        await pending.install();
        await relaunch();
      } catch {
        setState({ k: 'error', failure: 'install', info: pendingInfo });
      }
    },

    async openDownloadPage(): Promise<void> {
      await openUrl(RELEASES_URL);
    },

    onState(listener: (s: AppUpdateSnapshot) => void): () => void {
      stateListeners.add(listener);
      return () => stateListeners.delete(listener);
    },

    onNotice(listener: (n: AppUpdateNotice) => void): () => void {
      noticeListeners.add(listener);
      return () => noticeListeners.delete(listener);
    },
  };

  return host;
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

    // M4a: 应用自动更新（官方 updater 插件驱动的状态机，见上方 buildUpdates）。
    updates: buildUpdates(),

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
