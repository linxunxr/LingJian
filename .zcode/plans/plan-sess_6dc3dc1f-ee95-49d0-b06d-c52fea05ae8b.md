## 问题列表本地缓存方案

### 现状与目标
- 日志 .gz 已有文件级缓存（`downloader::download` 命中本地文件就不下载），浪费不在日志下载。
- 真正每次打云函数的是**首页问题列表**：`useIssues.loadIssues`（首页挂载）、切 tab、点刷新、`loadMore` 翻页，全部实时调 SCF `/issues`，而 SCF 每次都要回源 GitHub API（有速率限制）。
- 目标：列表先读本地 SQLite（毫秒级、零流量），后台静默回源刷新；只有首次使用/手动刷新才必须联网。翻页改为读本地库，不再翻一页打一次云函数。

### 数据层（src-tauri）
1. **新表 `issue_list`**（`migrations/002_issue_list.sql`，`cache.rs` 打开时执行）：每行对应一个远端 Issue 的列表元数据，与 `reports`（日志记录）解耦——没下载过日志的 Issue 也能进列表。
   列：`issue_number INTEGER PRIMARY KEY, report_id TEXT, issue_title TEXT, state TEXT, labels TEXT(JSON), issue_url TEXT, created_at TEXT, app_version TEXT, platform TEXT, realm TEXT, player_id TEXT, player_name TEXT, fetched_at TEXT`。
2. **cache.rs 新增方法**：
   - `upsert_issues(&[IssueListItem])`：批量替换式写入（事务），顺手把 `state/labels` 刷进去；
   - `list_issues(state: &str, page: u32, per_page: u32) -> (Vec<IssueListItem>, bool)`：按 `created_at DESC` 排序分页，`state` 支持 open/closed/all；
   - `issues_cached_at() -> Option<String>`：最新 `fetched_at`，前端展示"缓存于 X 分钟前"。
3. **模型**：`src-tauri/src/models/` 新增（或复用 `github::IssueListItem`，它 serde 双向，直接复用）。
4. **迁移幂等**：沿用 `001_init.sql` + cache.rs 里 `CREATE TABLE IF NOT EXISTS`/ALTER 的既有模式。

### 命令层（src-tauri/src/commands/issue.rs）
改造 `list_issues` 命令，加参数 `refresh: Option<bool>`：
- `refresh != true`（默认）：先读 `cache.list_issues`——有数据直接返回（附 `cachedAt`、`fromCache: true`），同时**后台 spawn 一次 SCF 拉取并 upsert 回库**（fire-and-forget，不阻塞返回，下次打开即最新）；后台失败静默（仅 log）。
- `refresh == true`（手动刷新按钮/切 tab 传 true）：同步回源 SCF + 落库 + 返回新数据；失败时**降级返回缓存**并带错误提示，而不是整屏报错。
- 翻页 `loadMore`：`refresh=false` 且页码>1 时直接读库（后台已全量/按页落库）。

### 前端层
1. `useIssues.ts`：
   - `loadIssues(opts?: { refresh?: boolean })` 传 refresh；首页挂载/翻页走缓存优先，刷新按钮和切 tab 传 `refresh: true`（切 tab 需要准确数据）；
   - state 增加 `fromCache: boolean`、`cachedAt?: string`；
   - `actOnIssue` 乐观更新后，把 state/labels 变化同步 upsert 进本地库（新命令 `update_issue_cache`，避免下次从缓存读到旧状态）。
2. `IssueList.vue`：`fromCache` 时在列表顶部显示一行细提示"缓存数据 · 更新于 X 前 · 点击刷新"（不打扰，可点击触发 `refresh: true`）。
3. 类型 `src/types/index.ts`：`IssueList` 增加 `fromCache?: boolean`、`cachedAt?: string`。

### 行为细节
- 后台回源按需拉取：只拉当前筛选 tab 对应的 state，`hasMore` 时逐页拉完（上限保护如 5 页）再 upsert，避免翻页时再打网络。
- 缓存无 TTL 强制过期（列表小、后台每次启动都刷新），但提供 `refresh: true` 手动强刷。
- 配置不完整时行为不变（静默跳过）。

### 测试
- Rust：`cache.rs` 单测覆盖新表 upsert/分页/state 筛选/空库；`cargo test --lib`。
- 前端：`useIssues.test.ts`、`IssueList` 相关测试补缓存分支断言；`npm test`。
- 手工验收：断网打开首页能看到缓存列表+提示；点刷新恢复在线行为。

### 提交拆分
1. `feat(cache): issue_list 缓存表与查询`（Rust 数据层+迁移+单测）
2. `feat(issues): 列表命令缓存优先+后台回源`（命令层）
3. `feat(ui): 首页问题列表读缓存与来源提示`（前端+测试）