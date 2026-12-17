# 灵鉴 LingJian

> 多游戏日志分析工具（游戏日志上报 + 鸿蒙应用本地日志）

## 更新记录

| 日期       | 变更内容                                                                                                                                                                                                 |
| ---------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 2026-12-17 | 按多游戏改造后的现状重写：简介、环境要求、项目结构、连接配置与分库、问题列表 / 排行榜 / MCP、日志格式、发布流程；项目结构补 `build.rs` 与权限文件说明                                                    |

此前的修改没有留记录。

灵鉴是日志上报系统的消费端工具：开发团队收到 GitHub Issue（玩家反馈）后，通过灵鉴一键下载并分析用户上报的 gzip 压缩日志，快速定位 bug 根因。同时支持导入鸿蒙应用本地日志（基于 [@huanyinfeng/logger](https://ohpm.openharmony.cn/) 库落盘的 App 日志，如星光音乐），拖入文件即可使用同一套分析能力。

灵鉴最初为《Path of Idle Immortals》的反馈排查而做，现在一套安装可以接入多款游戏：每个游戏一份连接配置（profile），激活哪个游戏，问题列表、最近分析、排行榜和本地缓存就切到哪个游戏的分库。

## 功能概览

- **Issue 分析**：输入 Issue URL / 编号 / reportId，自动解析 → 下载 → 缓存 → 分析（级别过滤、关键词搜索、时间线、错误聚合），可导出 MD / JSON / CSV
- **问题列表**：未处理 / 已处理 / 全部三个视角，本地缓存优先、打开即显示；可一键下载本地还没有的反馈日志，关单时记录解决版本号
- **反馈排行榜**：按玩家聚合反馈数与参与过的版本，可导出 CSV 供发奖核对
- **多游戏**：每个游戏一份连接配置，激活即切到该游戏的分库
- **本地日志导入**：`@huanyinfeng/logger` 落盘的文本日志及其压缩包
- **MCP / AI 接入**：内嵌 MCP server，把本地缓存的反馈与日志开放给 AI 编码代理（默认关闭）
- **自动更新**：Gitee + GitHub 双更新源，安装包经 Ed25519 签名验证

## 核心工作流

```text
输入 Issue URL / 编号 / reportId
        ↓
解析 GitHub Issue → 提取 reportId（Issue body 中的 HTML 注释）
        ↓
调用 SCF 下载端点 → 获取 .gz 压缩包
        ↓
gunzip 解压 → JSON 解析 → SQLite 缓存入库（当前游戏的分库）
        ↓
级别过滤 / 关键词搜索 / 时间线分析 / 错误聚合
        ↓
表格浏览 / 详情查看 / 导出报告（MD / JSON / CSV）
```

本地日志不走这条链路：文件直接解析入库，与分析 Issue 共用后面四步。

## 技术栈

| 层       | 技术                          | 说明                                                           |
| -------- | ----------------------------- | -------------------------------------------------------------- |
| 桌面框架 | [Tauri 2](https://tauri.app/) | Rust 后端 + 系统 WebView 前端                                  |
| 前端     | Vue 3 + TypeScript + Vite 6   | Composition API，模块级单例状态管理，vue-router                |
| 后端     | Rust                          | reqwest / flate2 / serde / rusqlite / regex / chrono / keyring |
| 存储     | SQLite (rusqlite)             | 每个游戏一个库文件，缓存 Issue 列表、上报记录与日志条目        |
| 凭证     | 系统 Keyring                  | Windows 凭据管理器 / macOS Keychain / Linux Secret Service     |
| 图表     | Chart.js                      | 散点图时间线                                                   |
| MCP      | rmcp + axum                   | 进程内 Streamable HTTP server，仅监听 127.0.0.1                |

## 环境要求

### 通用依赖

- **[Node.js](https://nodejs.org/)** ≥ 20（vitest 与 happy-dom 的要求；建议 LTS 版本）
- **[Rust](https://www.rust-lang.org/)** 稳定版工具链（含 `cargo`）。依赖中 `rmcp` 声明的最低版本是 1.88，其他依赖可能更高，直接用 `rustup default stable` 即可
- **[Git](https://git-scm.com/)**

### 平台特定

| 平台        | 额外依赖                                                                                                                                                                  |
| ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Windows** | [Microsoft Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) 或完整版 VS（含桌面 C++ 工作负载）；WebView2（Win10/11 通常已预装） |
| **macOS**   | Xcode Command Line Tools（`xcode-select --install`）                                                                                                                      |
| **Linux**   | 见 [Tauri 先决条件](https://v2.tauri.app/start/prerequisites/)，需 `webkit2gtk`、`libssl`、`libayatana-appindicator` 等                                                   |

> 💡 Windows 下构建需要 MSVC 工具链（`rustup default stable-x86_64-pc-windows-msvc`）。

## 快速开始

### 1. 克隆仓库

```bash
git clone https://github.com/linxunxr/LingJian.git
cd LingJian
```

### 2. 安装前端依赖

```bash
npm install
```

### 3. 开发模式运行

```bash
npm run tauri dev
```

该命令会同时启动：

- Vite 前端开发服务器（`http://localhost:1420`，热更新）
- Rust 后端编译与 Tauri 应用窗口

首次运行会自动弹出**首次启动引导**，按提示配置第一个游戏的 SCF 下载端点（URL 与 API Key，可即时验证连接）；之后在「设置 → 游戏连接」里可以添加更多游戏。

### 4. 构建生产版本

```bash
npm run tauri build
```

构建产物位于 `src-tauri/target/release/bundle/`：

| 平台    | 产物格式                      |
| ------- | ----------------------------- |
| Windows | `.msi` 安装包、`.exe`（NSIS） |
| macOS   | `.dmg`、`.app`                |
| Linux   | `.deb`、`.rpm`、`.AppImage`   |

> ⚠️ Linux/macOS 构建需在对应平台进行（Tauri 不支持交叉编译打包）。

只想以生产模式运行、不需要安装包时（例如验证 CSP），可以只编译可执行文件：

```bash
npm run tauri build -- --no-bundle
src-tauri/target/release/lingjian   # Windows 为 lingjian.exe
```

## 常用命令

| 命令                                 | 说明                                                     |
| ------------------------------------ | -------------------------------------------------------- |
| `npm run dev`                        | 仅启动前端 Vite 开发服务器（浏览器预览，无 Tauri 后端）  |
| `npm run tauri dev`                  | 启动完整桌面应用（开发模式）                             |
| `npm test`                           | 前端单元测试（vitest，含组件测试）                       |
| `npm run build`                      | 前端类型检查（`vue-tsc --noEmit`）+ 生产构建到 `dist/`   |
| `npm run tauri build`                | 构建可分发的安装包                                       |
| `npm run tauri build -- --no-bundle` | 只编译生产模式的可执行文件，不打包，不需要更新器签名密钥 |
| `cargo test --lib`                   | 运行 Rust 后端单元测试（`src-tauri/` 目录下）            |
| `cargo clippy --lib`                 | Rust 静态检查（`src-tauri/` 目录下）                     |
| `cargo fmt --check`                  | 检查 Rust 代码格式（`src-tauri/` 目录下）                |
| `cargo build`                        | 仅编译 Rust 后端（`src-tauri/` 目录下）                  |

## 项目结构

```text
LingJian/
├── src/                         # Vue 前端
│   ├── App.vue                  # 应用骨架（导航 + 全局快捷键 + 首次启动引导）
│   ├── router/                  # 路由配置（首页 / 分析 / 排行 / 设置）
│   ├── views/                   # 页面视图
│   │   ├── HomeView.vue         # 首页（Issue 输入 + 问题列表 + 最近分析）
│   │   ├── AnalyzeView.vue      # 分析页（过滤 / 时间线 / 表格 / 详情 / 导出）
│   │   ├── LeaderboardView.vue  # 反馈排行榜
│   │   └── SettingsView.vue     # 设置页（游戏连接 / MCP / 本地数据 / 更新）
│   ├── components/              # 可复用组件
│   │   ├── IssueInput.vue       # Issue 输入框
│   │   ├── IssueList.vue        # 问题列表（tab / 分页 / 下载缺失日志）
│   │   ├── LogFilter.vue        # 日志过滤（级别 / tag / 关键词）
│   │   ├── LogTable.vue         # 虚拟滚动日志表格
│   │   ├── LogDetail.vue        # 单条日志详情 + JSON 数据
│   │   ├── Timeline.vue         # Chart.js 散点图时间线
│   │   ├── ErrorAggregates.vue  # 错误聚合面板
│   │   ├── ReportMetaCard.vue   # 上报信息卡片（用户反馈 / 版本 / 截图）
│   │   ├── CommentDialog.vue    # Issue 评论对话框
│   │   ├── LabelDialog.vue      # Issue 标签管理对话框
│   │   ├── CloseIssueDialog.vue # 关闭 Issue 对话框（记录解决版本号）
│   │   ├── Onboarding.vue       # 首次启动引导
│   │   ├── UpdateCard.vue       # 应用更新卡片
│   │   ├── DataCard.vue         # 本地数据管理（目录 / 大小 / 迁移）
│   │   ├── McpCard.vue          # MCP 配置卡片
│   │   └── AppDialog.vue        # 通用对话框
│   ├── composables/             # 组合式状态管理
│   │   ├── useSettings.ts       # 游戏连接配置（profile）读写 + 凭证
│   │   ├── useIssues.ts         # 问题列表与 Issue 操作
│   │   ├── useAnalysis.ts       # 分析流程状态机
│   │   ├── useLeaderboard.ts    # 排行榜聚合与导出
│   │   ├── useExport.ts         # 导出流程封装
│   │   └── useUpdater.ts        # 自动更新状态机
│   ├── assets/fonts/            # 随包内置的界面字体（Plus Jakarta Sans，OFL-1.1）
│   ├── types/                   # TypeScript 类型定义
│   ├── utils/                   # 工具函数（格式化等）
│   └── styles/                  # 全局样式与主题
│
├── src-tauri/                   # Rust 后端 + Tauri 配置
│   ├── src/
│   │   ├── lib.rs               # 应用入口（插件注册 + 命令表 + 状态装配）
│   │   ├── main.rs              # 二进制入口
│   │   ├── commands/            # Tauri 命令（前端可调用）
│   │   │   ├── issue.rs         # Issue 解析 / 列表同步 / Issue 操作
│   │   │   ├── download.rs      # 反馈日志与截图下载
│   │   │   ├── import.rs        # 本地日志导入
│   │   │   ├── analyze.rs       # 日志分析
│   │   │   ├── reports.rs       # 最近上报列表与详情
│   │   │   ├── export_.rs       # 导出（MD / JSON / CSV）
│   │   │   ├── secret.rs        # 凭证钥匙串读写
│   │   │   ├── settings.rs      # 连接验证与明文密钥迁移
│   │   │   ├── storage.rs       # 激活游戏切换与数据目录管理
│   │   │   └── mcp.rs           # MCP 开关与状态命令
│   │   ├── services/            # 业务逻辑层
│   │   │   ├── github.rs        # Issue 标识解析（URL / 编号 / reportId）
│   │   │   ├── downloader.rs    # 下载 + gzip 解压 + 体积上限
│   │   │   ├── text_log.rs      # 文本日志（huanyinfeng/logger）解析
│   │   │   ├── cache.rs         # SQLite 缓存（分库 / 代际校验）
│   │   │   ├── analyzer.rs      # 统计分析引擎
│   │   │   ├── exporter.rs      # 报告生成器
│   │   │   ├── report_time.rs   # 上报时间取值
│   │   │   ├── secret.rs        # keyring 封装
│   │   │   └── paths.rs         # 数据目录解析（便携 / 降级 / 迁移）
│   │   ├── mcp/                 # MCP server（工具定义 / DTO / 生命周期）
│   │   └── models/              # 数据模型
│   ├── build.rs                 # Tauri 构建脚本（应用命令白名单清单）
│   ├── migrations/              # SQLite 迁移脚本
│   ├── capabilities/            # Tauri 主窗口权限（逐命令放行）
│   ├── icons/                   # 应用图标
│   └── tauri.conf.json          # Tauri 构建配置（含 CSP 与更新端点）
│
├── scripts/                     # 发布链路脚本（生成更新清单、同步与校验 Gitee）
├── .github/workflows/
│   ├── ci.yml                   # push / PR 到 master：单测 + 类型检查与构建
│   ├── release.yml              # 推送 v* tag：多平台构建 + 签名 + 发布 + 同步 Gitee
│   └── resync-gitee.yml         # 手动触发：补传 Gitee 附件
│
└── docs/                        # 设计与操作文档
```

## 配置说明

### 游戏连接配置

每个游戏一份 profile，在「设置 → 游戏连接」里以 tab 管理：切换 tab 编辑对应游戏，点「激活」立即生效。

| 字段    | 说明                                                                                                                                                                                                                                   |
| ------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 显示名  | 界面上的名字，随意填写                                                                                                                                                                                                                 |
| gameId  | SCF 路由用的游戏标识，同时决定分库文件名 `lingjian-<gameId>.db`。只能包含字母、数字、连字符、下划线，不超过 64 个字符，且需符合 SCF 侧的路由规则 `^[a-z][a-z0-9-]*$`（小写字母开头）；留空表示服务端默认游戏，沿用历史的 `lingjian.db` |
| SCF URL | 该游戏日志上报服务的下载端点                                                                                                                                                                                                           |
| API Key | 端点鉴权密钥，存系统钥匙串，不落明文                                                                                                                                                                                                   |

激活某个游戏后，SQLite 重开到它的分库——不同游戏的 Issue 编号会撞车，缓存、上报记录、排行榜因此全部按游戏隔离；MCP 读取的也是激活游戏的数据。重启后按上次激活的游戏打开。旧版本的单份连接配置在升级后自动迁移为「默认游戏」profile，行为不变。

只分析本地日志不需要任何连接配置。

### 凭证存储

| 内容                                      | 存储位置                     | 说明                                                                 |
| ----------------------------------------- | ---------------------------- | -------------------------------------------------------------------- |
| SCF API Key（每个游戏一份）               | 系统 Keyring                 | 加密存储：Windows 凭据管理器 / macOS Keychain / Linux Secret Service |
| 游戏连接配置（显示名 / gameId / SCF URL） | 本地配置文件 `settings.json` | 明文（`tauri-plugin-store`，非敏感信息）                             |

### 数据位置

灵鉴采用**便携优先**策略，避免占用 C 盘：

1. **便携模式（默认）**：数据存放在安装目录下的 `data/` 子目录（如 `D:\LingJian\data\`），跟随安装位置，卸载即清除
2. **系统模式（降级）**：当安装目录无写权限（如装在 `Program Files`）时，自动降级到系统默认目录
3. **自定义目录**：可在「设置 → 本地数据」中手动指定任意磁盘位置，数据自动迁移

数据目录内容：

- `lingjian.db` — 默认游戏（gameId 留空的 profile）的 SQLite 数据库
- `lingjian-<gameId>.db` — 其余各游戏的分库（Issue 列表缓存 + 上报记录 + 日志条目）
- `cache/` — gzip 压缩包与反馈截图的本地缓存（离线复用）

> 💡 **建议**：安装时选择非系统盘目录（如 D 盘），数据自动便携存储，无需额外配置。
> Windows 安装包为 NSIS exe，安装向导支持自定义安装路径。

降级时的系统默认目录：

| 平台    | 路径                                              |
| ------- | ------------------------------------------------- |
| Windows | `%APPDATA%\com.lingjian.app\`                     |
| macOS   | `~/Library/Application Support/com.lingjian.app/` |
| Linux   | `~/.local/share/com.lingjian.app/`                |

> 无论数据目录在哪，系统目录下都会保留一个 `data_dir.txt` 标记文件（记录当前数据目录路径），用于跨重启/升级保持一致。

## 使用指南

### 基本分析流程

1. **首页**输入 Issue URL（如 `https://github.com/owner/repo/issues/42`）、编号（`#42`）或直接输入 reportId
2. 点击「分析」，灵鉴会自动完成：解析 Issue → 下载日志 → 缓存 → 分析
3. 跳转**分析页**查看结果

### 问题列表

首页「问题列表」有**未处理 / 已处理 / 全部**三个 tab，各带数量徽标。数据来自本地缓存，打开即显示，后台静默回源刷新；顶部提示「缓存数据 · 更新于 X 前」，点「刷新」可强制回源。

- **⇩ 日志**：一次性下载本地还没有的反馈日志（当前 tab 范围），下载后可直接打开分析，MCP 读取的也是这份本地数据
- **Issue 操作**：每条 Issue 可展开**添加评论**、**管理标签**、**关闭 / 重新打开**；分析页里从「最近分析」进入的 Issue 也有同一组操作
- **关闭时记录解决版本号**：关闭弹窗里填写版本号（如 `0.9.19`），灵鉴会追加 `v0.9.19` 标签并发表解决评论

评论、标签、关闭操作都经 SCF 服务端转发到 GitHub，灵鉴不直连 GitHub。

### 反馈排行榜

「排行」页拉取当前游戏的全部反馈 Issue，按玩家 ID 聚合：反馈数排名、Steam / 设备身份徽标、首次与最近上报时间、参与过的客户端版本、每条 Issue 的直达链接。

- 进入页面默认只增量拉取新数据，本地秒开
- **全量同步**：重新拉取远端全部反馈并清理远端已删除的条目，数据存疑或发奖前核对时使用
- **导出 CSV**：导出排行榜为发奖名单（带 BOM，Excel 打开中文不乱码），含排名 / 玩家 ID / 昵称 / 反馈数 / 上报时间 / 版本 / Issue 编号

### 本地日志导入

点「导入本地日志」或直接把文件拖进窗口，可导入 `@huanyinfeng/logger` 落盘的 `.log` / `.txt` 文本日志，以及 gzip、zlib 压缩包（该库「导出日志」生成的 `.zip` 实为 zlib 单流，按文件内容自动识别）。多选时逐个导入，不需要配置 SCF。

### MCP / AI 接入

灵鉴内嵌 MCP server（Streamable HTTP），把本地缓存的反馈和日志开放给 ZCode 等 AI 编码代理，形成「用户上报 → 灵鉴分析 → AI 定位修复」的闭环。默认关闭，在「设置 → MCP / AI 接入」里开启，默认地址 `http://127.0.0.1:3920/mcp`（端口可改，开关即改即生效）；卡片里可一键复制 ZCode 配置片段。

共 12 个工具，分两组：

| 分组                                | 工具                                                                                                                                                                  |
| ----------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 查询与同步                          | `list_issues`、`list_remote_issues`、`issue_stats`、`get_report`、`get_report_screenshots`、`analyze_report`、`query_logs`、`sync_latest`（拉远端列表并增量下载日志） |
| 回写 GitHub（需开启「允许写操作」） | `add_comment`、`update_labels`、`close_issue`（可传解决版本号，与界面关单同流程）、`reopen_issue`                                                                     |

server 仅监听本机回环地址，并校验 Host、拒绝带 Origin 的请求，调用方限于本机进程；没有逐请求鉴权，本机的其他进程可以调用。「允许写操作」默认关闭，请确认信任调用方后再开。接入步骤见 [ZCode MCP 接入设计方案](docs/ZCode%20MCP%20接入设计方案.md)。

### 分析页功能

| 功能           | 操作                                                                |
| -------------- | ------------------------------------------------------------------- |
| **上报信息**   | 用户反馈原文、客户端版本 / 平台 / 境界 / 游玩时长，反馈截图点击放大 |
| **级别过滤**   | 点击 DEBUG / INFO / WARN / ERROR / FATAL 标签多选                   |
| **模块筛选**   | tag 下拉框多选                                                      |
| **关键词搜索** | 输入框（命中 message 或 data 字段）                                 |
| **时间线**     | 散点图展示 WARN / ERROR 分布，hover 看详情                          |
| **错误聚合**   | 相同错误消息去重计数 + 首末次时间                                   |
| **日志浏览**   | 虚拟滚动表格（支持 500+ 条流畅渲染），点击行查看详情                |
| **导出**       | 导航栏 MD / JSON / CSV 按钮，选择保存路径                           |

### 自动更新

灵鉴内置自动更新机制（Tauri Updater），更新源双通道容灾：

- **主源**：Gitee（国内访问快，零费用）
- **兜底源**：GitHub Release（Gitee 不可用时自动回退）

- **启动时**自动静默检查更新，若有新版本，导航栏右侧出现绿色「新版本」闪烁提示
- 点击提示或进入「设置」页底部「应用更新」卡片，可查看新版本号、发布日期和更新说明
- 点击「下载并安装」自动下载签名验证后的安装包，完成后自动重启

更新流程包含 Ed25519 签名验证，确保安装包未被篡改。

### 键盘快捷键

| 快捷键                          | 功能             |
| ------------------------------- | ---------------- |
| `Ctrl` + `F`（macOS `⌘` + `F`） | 聚焦当前页搜索框 |
| `Esc`                           | 分析页返回首页   |

### 最近分析

首页「最近分析」列表展示已下载的上报记录，点击可直接重新打开分析结果（从本地 SQLite 缓存读取，无需重新下载）。

## 开发说明

### 单元测试

```bash
npm test              # 前端（vitest + @vue/test-utils，仓库根目录）
cd src-tauri
cargo test --lib      # Rust 后端
```

后端覆盖 Issue URL 与 reportId 解析、gzip 解压与体积上限、日志字段兼容、级别统计、错误聚合、CSV 转义与公式注入防护、导出格式、分库切换的代际校验、上报时间取值等；前端覆盖分析流程状态机、导出、连接配置与 gameId 校验、各对话框、排行榜与格式化工具。

### 日志格式约定

灵鉴解析的上报包 JSON 结构：

```json
{
  "timestamp": "2026-06-08T14:35:22Z",
  "logs": [
    {
      "timestamp": "2026-06-08T14:35:22Z",
      "level": "ERROR",
      "tag": "战斗",
      "message": "灵气溢出",
      "data": { "value": -120 }
    }
  ],
  "mainLogTail": ["2026-06-08T14:30:02Z [FATAL] 主进程崩溃"]
}
```

字段说明：

- 顶层 `timestamp`：日志包生成时间。早期设计文档里写作 `exportedAt`，两个都认
- 顶层 `mainLogTail`：可选，主进程落盘日志的尾部行（客户端 v0.22.1 起携带），与 `logs` 合并后按全字段去重
- `logs[].timestamp`：ISO 8601 时间戳
- `level`：`DEBUG` / `INFO` / `WARN` / `ERROR` / `FATAL`（大小写不敏感；未知级别降级为 `INFO`，不阻断整份日志）
- `tag`：模块 / 功能标签（依次回退到 `category`、`module` 字段，都没有时记为「未知」）
- `message`：日志消息
- `data`：可选的结构化附加数据

### 命名约定

- Rust 遵循 snake_case，通过 `#[serde(rename_all = "camelCase")]` 与前端 camelCase 对齐
- 前端类型定义集中在 `src/types/index.ts`，与 Rust models 保持字段一致

### 内容安全策略（CSP）

生产包启用 `src-tauri/tauri.conf.json` 里配置的 CSP，禁止内联脚本与内联事件处理器。新增外部资源（字体、图片、接口域名）时必须在这里放行，否则会被静默拦截。

**开发模式下 CSP 不生效**（页面由 Vite 提供），CSP 相关的改动必须用生产构建验证，步骤见 [AGENTS.md](AGENTS.md)。

## 发布流程

应用通过 GitHub Actions 自动构建发布，触发条件为推送 `v*` 格式的 tag。完整说明见 [发布与自动更新操作指南](docs/发布与自动更新操作指南.md)。

### 前置配置（仅首次）

在 GitHub 仓库 Settings → Secrets and variables → Actions 中添加三个 Secret：

| Secret 名称                          | 说明                                                                       |
| ------------------------------------ | -------------------------------------------------------------------------- |
| `TAURI_SIGNING_PRIVATE_KEY`          | Ed25519 私钥（base64 长字符串）                                            |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 私钥密码                                                                   |
| `GITEE_TOKEN`                        | Gitee 私人访问令牌，同步发行版与更新清单到 Gitee；未配置时同步步骤自动跳过 |

> ⚠️ 私钥由 `npx tauri signer generate` 生成，**切勿提交到仓库或泄露**。丢失私钥将无法发布可更新的版本。

### 发布新版本

```bash
# 1. 更新版本号，五处必须一致：
#    package.json、src-tauri/tauri.conf.json、src-tauri/Cargo.toml、
#    src-tauri/Cargo.lock（改完 Cargo.toml 后在 src-tauri/ 执行 cargo check 自动更新）、
#    package-lock.json（顶部两处的 version）
# 2. 在 CHANGELOG.md 里把该版本标题中的「未发布」换成日期
# 3. 提交变更
git add -A
git commit -m "chore: 发布 v0.5.7"

# 4. 打 tag 并推送
git tag v0.5.7
git push origin v0.5.7
```

推送 tag 后，GitHub Actions 依次执行三个 job：

1. `publish`：Windows / macOS (x86_64 + aarch64) / Linux 并行构建，用私钥签名安装包，创建 GitHub Release
2. `manifest-to-github`：从 Release 产物和 CHANGELOG 生成更新清单 `latest.json`，上传到 Release assets（兜底更新源）
3. `sync-to-gitee`：在 Gitee 创建发行版、上传附件、提交 `latest.json` 到仓库根（国内主更新源）。先提交指向 GitHub 的保底清单，附件齐全后才换成 Gitee 直链；附件没传齐时用 `resync-gitee` 工作流补传

已安装旧版本的应用下次启动时自动检测到更新。

构建产物：

| 平台    | 安装包                         |
| ------- | ------------------------------ |
| Windows | `.msi` / `.exe` (NSIS)         |
| macOS   | `.dmg` (Intel + Apple Silicon) |
| Linux   | `.deb` / `.rpm` / `.AppImage`  |

> 💡 本地构建签名版本（测试用）：设置环境变量 `TAURI_SIGNING_PRIVATE_KEY` 和 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 后执行 `npm run tauri build`。

## 相关文档

- [灵鉴日志分析工具设计方案](docs/灵鉴日志分析工具设计方案.md) — 工具初版设计（v1.0）
- [日志上报系统设计方案](docs/日志上报系统设计方案.md) — 上报系统（游戏客户端 + SCF + 存储）完整方案
- [ZCode MCP 接入设计方案](docs/ZCode%20MCP%20接入设计方案.md) — MCP server 设计与 AI 工具接入步骤
- [发布与自动更新操作指南](docs/发布与自动更新操作指南.md) — 发布流程、更新源与故障处理
- [Tauri2深入分析](docs/Tauri2深入分析.md) — 基于 Tauri 2 的项目骨架、Commands、插件、权限与构建分发

## 许可证

[MIT](LICENSE) © linxunxr

界面字体 Plus Jakarta Sans 随包内置，遵循 [SIL Open Font License 1.1](src/assets/fonts/OFL.txt)。
