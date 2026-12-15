# BaoCut 时间线格式速览（TUI 数据层起点）

> 权威定义：`crates/timeline/src/schema.rs`（Rust serde，单源，4252 行）。
> TypeScript 镜像：`packages/protocol/src/video.ts`（手写镜像，字段一一对应）。
> 引擎语义与校验都在 Rust，TS 类型只做镜像。本文件是给 Rust TUI 数据层的地图。

## 顶层 `TimelineDocument`

```jsonc
{
  "bcutTimeline": "0.13",          // version（读取期就地升版 0.1/0.2/0.3 → 当前版）
  "sources": { "main": {…}, "src-a1": {…} },  // 素材库 BTreeMap<id, Source>
  "clips": [ {…} ],                // 主轨片段 Vec<Clip>
  "tracks": [ {…} ],               // 覆盖/音频轨 Vec<Track>
  "main": {…} | null,              // 主媒体/转录
  "template": {…} | null           // 套的模板实例（0.4 新增）
}
```

## `Source`（素材库条目）

```jsonc
{
  "path": "rec/narration.wav",   // 相对/绝对路径
  "hash": "…",                    // 媒体指纹（去重、项目媒体）
  "kind": "audio" | "video" | "image",  // SourceKind（缺省=导入的普通素材）
  "duration": 12.34,              // 秒
  "naturalW": 1920, "naturalH": 1080,
  "hasAudio": true,
  "poster": "…",                  // 缩略图
  "cuts": [ { "id": "…", "t0": 0, "t1": 3.2, "ref": "…" } ],  // 源内裁切段（排序、不重叠）
  "origin": "ai",                 // 仅 "ai"（图像生成结果）
  "provenance": "…"               // 出处侧车 .json（image-gen 元数据）
}
```

`Cut = { id, t0, t1, ref? }`（`t1 > t0 >= 0`，`t0` 单调、不重叠）。

## `Clip`（主轨片段）

```jsonc
{
  "id": "clip-1",
  "srcId": "main",     // 缺省 "main"
  "in": 1.5,           // 素材入点（秒）
  "out": 9.8,          // 出点（秒）
  "rate": 1.0          // 缺省 1.0
}
```

## `Track`（覆盖/音频轨）

```jsonc
{
  "id": "track-1",
  "kind": "overlay" | "audio",   // TrackKind（lowercase）
  "name": "字幕",
  "hidden": false, "locked": false, "muted": false,
  "elements": [ {…} ]            // Vec<Element>
}
```

## `Element`（轨道上的元素，大头）

```jsonc
{
  "id": "el-1",
  "kind": "text",        // ElementKind（见下）
  "name": "标题",
  "role": "…",           // ElementRole
  "start": 2.0,          // TimeValue：秒 或 锚点引用
  "end": 6.5,            // TimeValue
  "place": { "x": 0.5, "y": 0.2, "w": 0.4, "h": 0.15 },  // Place（归一化）
  "verticalAlign": "top" | "center" | "bottom",
  "srcId": "src-a1",     // 媒体元素引用素材
  "srcStart": 0.0,
  // …（还有 style / 动画 / 关键帧 / 遮罩 / 滤镜等，见 Element 的其余字段）
}
```

**`TimeValue = Seconds(f64) | Anchor(String)`** —— 锚点引用（词/句/实例的语义锚点），是 TUI 排版层最需要小心的：`start/end` 可能不是数字，而是指向 `speech-doc` 里某个词/句的引用。

## `ElementKind` 闭集（12 种）

```
Text · Image · Video · Audio · Shape · Sticker · Visualizer · Progress · Draw · Placeholder · Confetti · Whiteboard
```

## 给 TUI 的关键提醒

1. **`start`/`end` 是 `TimeValue`**（数字或锚点引用字符串）——TUI 画时间线时要先把锚点解析成秒（经 `speech-doc`/`timeline` 的解析），不能直接当 f64。
2. **`cuts` 是源内裁切**：一个 `Source` 可能被裁成多段，`Clip`/`Element` 的 `in/out` 是相对裁切段的，不是相对源的——计算绝对时间要叠 `Cut.t0`。
3. **`clips`（主轨）与 `tracks[].elements`（覆盖/音频轨）分开**：主轨是连续媒体（语音/视频），覆盖轨是叠加元素（字幕/贴纸/图形）。
4. **`main` source + `transcript`**：字幕轨的元素常用锚点钉在 `main` 转录的某个词/句上——这是「跟着语音走」的关键，TUI 若做语音驱动排版必须处理。
5. **只读 TUI 最小可行**：读 `sources`/`clips`/`tracks` 画波形+片段条，即可先出「时间线概览」；写操作（拖/裁/排）再逐层接引擎 `crates/timeline` 的 ops。

## 建议 TUI 分层

```
ratatui 界面层（键盘/鼠标 → 意图）
        ↓
编辑操作层（对齐 crates/timeline 的 ops：move/trim/insert/arrange）
        ↓
数据层（TimelineDocument 的 serde JSON，直读直写 .bcut 工程文件）
        ↓
引擎层（crates/video-engine + compositor + subtitle-render，渲染/合成）
        ↓
预览（分屏 mpv，或终端 ASCII 波形）
```

- 能**直接依赖** `crates/timeline` + `crates/video-engine`（自用/内容创作许可允许）→ 数据层零重写。
- 想**独立实现**：照本文件 schema 自己 serde，仅「格式兼容」。
