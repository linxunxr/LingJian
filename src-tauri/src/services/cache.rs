use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::models::log_entry::{LogEntry, LogLevel};
use crate::models::report::Report;
use crate::services::github::IssueListItem;

/// issue_list 缓存按 state 的计数（open/closed 实存，all 为两者之和）
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct IssueCounts {
    pub open: u32,
    pub closed: u32,
    pub all: u32,
}

/// 锁内持有的连接及其所属库的元信息
struct Db {
    conn: Connection,
    /// 当前库文件路径（诊断信息用）
    path: PathBuf,
    /// 代际：open 为 1，每次 reopen 加 1，唯一标识「这一次的库」
    epoch: u64,
}

/// SQLite 缓存，持有连接（内部可变，跨线程共享）。
///
/// # 切库与在途任务
/// [`reopen`](Self::reopen) 在锁内换掉连接，但调用方手里的 `Arc<Cache>` 不变。
/// 跨 `await` 的多步流程（增量同步、批量下载）如果在切库之后才落库，
/// 数据会写进另一个游戏的库——全量同步收尾的清理甚至会拿旧游戏的远端清单
/// 去清另一个游戏的库。因此写方法都要求带上流程开始时取得的代际
/// （[`epoch`](Self::epoch)），代际不符返回 `Ok(None)`（未写入），调用方据此中止流程。
pub struct Cache {
    db: Mutex<Db>,
    /// 在跑的后台增量同步所属的代际：同一代库同时只允许一个
    bg_sync: Mutex<Option<u64>>,
}

/// 多步同步/下载流程的错误。
///
/// 除常规错误信息外只有「库已切换」一种：流程执行期间用户切了游戏，
/// 后续写入全部被 Cache 拒绝，流程必须整体中止，不能当作成功继续往下走。
#[derive(Debug)]
pub enum FlowError {
    Message(String),
    /// 流程执行中数据库被 reopen 切换，未写入的部分已丢弃
    StaleDb,
}

impl From<String> for FlowError {
    fn from(e: String) -> Self {
        FlowError::Message(e)
    }
}

impl std::fmt::Display for FlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlowError::Message(m) => write!(f, "{m}"),
            FlowError::StaleDb => write!(f, "数据库已切换，本次操作已中止，请重试"),
        }
    }
}

impl FlowError {
    /// 把带代际校验的写入结果转成流程结果：`Ok(None)`（库已切换）即 `Err(StaleDb)`。
    pub fn written<T>(result: Result<Option<T>, String>) -> Result<T, Self> {
        result?.ok_or(FlowError::StaleDb)
    }
}

/// 后台增量同步的登记凭证，drop 时解除登记（任务结束或被丢弃都会走到）
pub struct BgSyncGuard(Arc<Cache>, u64);

impl Drop for BgSyncGuard {
    fn drop(&mut self) {
        // 只解除自己那一代的登记：期间切过库的话，槽位已被新一代的任务占用
        if let Ok(mut running) = self.0.bg_sync.lock() {
            if *running == Some(self.1) {
                *running = None;
            }
        }
    }
}

impl Cache {
    /// 打开/创建数据库并执行初始化迁移
    pub fn open(db_path: &Path) -> Result<Self, String> {
        let conn = init_connection(db_path)?;

        Ok(Self {
            db: Mutex::new(Db {
                conn,
                path: db_path.to_path_buf(),
                epoch: 1,
            }),
            bg_sync: Mutex::new(None),
        })
    }

    /// 切换到另一个数据库文件（多游戏分库，commands 层零改动）。
    ///
    /// 新库打开、迁移成功后才在锁内替换连接并递增代际——中途失败时旧库照常可用。
    /// 切换后所有查询自然落到新库；此前取得旧代际的在途任务，写入会被拒绝。
    pub fn reopen(&self, db_path: &Path) -> Result<(), String> {
        let conn = init_connection(db_path)?;
        let mut db = self.db.lock().map_err(|e| format!("数据库锁失败: {e}"))?;
        db.conn = conn;
        db.path = db_path.to_path_buf();
        db.epoch += 1;
        Ok(())
    }

    /// 当前库的代际。跨 `await` 的多步流程在开始时取一次，之后每次写入都带上它。
    pub fn epoch(&self) -> u64 {
        self.db.lock().map(|db| db.epoch).unwrap_or(0)
    }

    /// 代际是否仍是当前库（多步流程在耗时步骤之前用它短路，避免切库后做无用功）
    pub fn is_current(&self, epoch: u64) -> bool {
        self.epoch() == epoch
    }

    /// 当前库文件路径（诊断信息用）
    pub fn db_path(&self) -> PathBuf {
        self.db.lock().map(|db| db.path.clone()).unwrap_or_default()
    }

    /// 登记一个后台增量同步：这一代库已有任务在跑时返回 None，调用方直接跳过。
    /// 返回的凭证在 drop 时解除登记。
    pub fn begin_bg_sync(self: &Arc<Self>, epoch: u64) -> Option<BgSyncGuard> {
        let mut running = self.bg_sync.lock().ok()?;
        if *running == Some(epoch) {
            return None;
        }
        *running = Some(epoch);
        Some(BgSyncGuard(self.clone(), epoch))
    }

    /// 在锁内校验代际后执行写操作；库已切换返回 None（未写入）。
    /// 校验与写入在同一把锁内完成，不存在「校验通过后、写入前恰好切库」的窗口。
    fn write_at<T>(
        &self,
        epoch: u64,
        write: impl FnOnce(&mut Connection) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let mut db = self.db.lock().map_err(|e| format!("数据库锁失败: {e}"))?;
        if db.epoch != epoch {
            return Ok(None);
        }
        write(&mut db.conn).map(Some)
    }

    /// 在锁内校验代际后执行读操作；库已切换返回 None
    fn read_at<T>(
        &self,
        epoch: u64,
        read: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let db = self.db.lock().map_err(|e| format!("数据库锁失败: {e}"))?;
        if db.epoch != epoch {
            return Ok(None);
        }
        read(&db.conn).map(Some)
    }

    /// 写入一条上报记录及其日志（已存在则覆盖）。
    /// 返回 None 表示库已切换、未写入。
    pub fn save_report(
        &self,
        epoch: u64,
        report: &Report,
        entries: &[LogEntry],
    ) -> Result<Option<()>, String> {
        // 截图 key 列表以 JSON 文本落库（SQLite 无数组类型）
        let screenshot_keys_json = report
            .screenshot_keys
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| format!("序列化截图 key 失败: {e}"))?;

        self.write_at(epoch, |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| format!("开启事务失败: {e}"))?;

            // upsert report。不用 INSERT OR REPLACE：它靠「先删旧行再插入」解决冲突，
            // 开启外键约束后旧行被删时已有的 log_entries 会成为悬空引用而被拒绝
            tx.execute(
                "INSERT INTO reports
                    (report_id, issue_number, issue_title, app_name, app_version, platform, realm,
                     play_time, user_description, screenshot_keys, report_time, log_count, downloaded_at)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(report_id) DO UPDATE SET
                    issue_number = excluded.issue_number,
                    issue_title = excluded.issue_title,
                    app_name = excluded.app_name,
                    app_version = excluded.app_version,
                    platform = excluded.platform,
                    realm = excluded.realm,
                    play_time = excluded.play_time,
                    user_description = excluded.user_description,
                    screenshot_keys = excluded.screenshot_keys,
                    report_time = excluded.report_time,
                    log_count = excluded.log_count,
                    downloaded_at = excluded.downloaded_at",
                params![
                    report.report_id,
                    report.issue_number,
                    report.issue_title,
                    report.app_name,
                    report.app_version,
                    report.platform,
                    report.realm,
                    report.play_time.map(|v| v as i64),
                    report.user_description,
                    screenshot_keys_json,
                    report.report_time,
                    report.log_count as i64,
                    report.downloaded_at,
                ],
            )
            .map_err(|e| format!("写入 report 失败: {e}"))?;

            // 先删旧日志再插入（重复下载场景）
            tx.execute(
                "DELETE FROM log_entries WHERE report_id = ?",
                params![report.report_id],
            )
            .map_err(|e| format!("清理旧日志失败: {e}"))?;

            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO log_entries
                            (report_id, seq, timestamp, level, tag, message, data_json)
                         VALUES (?,?,?,?,?,?,?)",
                    )
                    .map_err(|e| format!("预编译失败: {e}"))?;

                for (seq, e) in entries.iter().enumerate() {
                    let data_json = e.data.as_ref().map(|v| v.to_string());
                    stmt.execute(params![
                        report.report_id,
                        seq as i64,
                        e.timestamp,
                        e.level.as_str(),
                        e.tag,
                        e.message,
                        data_json,
                    ])
                    .map_err(|e| format!("写入日志失败: {e}"))?;
                }
            }

            tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;
            Ok(())
        })
    }

    /// 读取某次上报的全部日志条目
    pub fn get_entries(&self, report_id: &str) -> Result<Vec<LogEntry>, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let mut stmt = conn
            .prepare(
                "SELECT timestamp, level, tag, message, data_json
                 FROM log_entries
                 WHERE report_id = ?
                 ORDER BY seq ASC",
            )
            .map_err(|e| format!("查询预编译失败: {e}"))?;

        let rows = stmt
            .query_map(params![report_id], |row| {
                let timestamp: String = row.get(0)?;
                let level_str: String = row.get(1)?;
                let tag: String = row.get(2)?;
                let message: String = row.get(3)?;
                let data_json: Option<String> = row.get(4)?;
                let data = match data_json {
                    Some(s) => serde_json::from_str(&s).ok(),
                    None => None,
                };
                Ok((timestamp, level_str, tag, message, data))
            })
            .map_err(|e| format!("查询失败: {e}"))?;

        let mut entries = Vec::new();
        for r in rows {
            let (timestamp, level_str, tag, message, data) =
                r.map_err(|e| format!("读取行失败: {e}"))?;
            let level = LogLevel::parse(&level_str)
                .ok_or_else(|| format!("数据库中存在未知级别: {level_str}"))?;
            entries.push(LogEntry {
                timestamp,
                level,
                tag,
                message,
                data,
            });
        }
        Ok(entries)
    }

    /// 列出最近的若干条上报记录
    pub fn list_recent_reports(&self, limit: usize) -> Result<Vec<Report>, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let mut stmt = conn
            .prepare(
                "SELECT report_id, issue_number, issue_title, app_name, app_version, platform, realm,
                        play_time, user_description, screenshot_keys, report_time, log_count, downloaded_at
                 FROM reports
                 ORDER BY downloaded_at DESC
                 LIMIT ?",
            )
            .map_err(|e| format!("查询预编译失败: {e}"))?;

        let rows = stmt
            .query_map(params![limit as i64], row_to_report)
            .map_err(|e| format!("查询失败: {e}"))?;

        let mut reports = Vec::new();
        for r in rows {
            reports.push(r.map_err(|e| format!("读取行失败: {e}"))?);
        }
        Ok(reports)
    }

    /// 获取单个 report 元信息
    pub fn get_report(&self, report_id: &str) -> Result<Option<Report>, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let mut stmt = conn
            .prepare(
                "SELECT report_id, issue_number, issue_title, app_name, app_version, platform, realm,
                        play_time, user_description, screenshot_keys, report_time, log_count, downloaded_at
                 FROM reports
                 WHERE report_id = ?",
            )
            .map_err(|e| format!("查询预编译失败: {e}"))?;

        let mut rows = stmt
            .query_map(params![report_id], row_to_report)
            .map_err(|e| format!("查询失败: {e}"))?;

        match rows.next() {
            None => Ok(None),
            Some(r) => Ok(Some(r.map_err(|e| format!("读取行失败: {e}"))?)),
        }
    }

    /// 批量 upsert Issue 列表缓存（fetched_at 记为本次写入时刻）。
    /// 返回 None 表示库已切换、未写入。
    pub fn upsert_issues(&self, epoch: u64, items: &[IssueListItem]) -> Result<Option<()>, String> {
        let fetched_at = chrono::Utc::now().to_rfc3339();
        self.write_at(epoch, |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| format!("开启事务失败: {e}"))?;

            {
                let mut stmt = tx
                    .prepare(
                        "INSERT OR REPLACE INTO issue_list
                            (issue_number, report_id, issue_title, state, labels, issue_url,
                             created_at, app_version, platform, realm, player_id, player_name, fetched_at)
                         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    )
                    .map_err(|e| format!("预编译失败: {e}"))?;

                for item in items {
                    // 标签列表以 JSON 文本落库（SQLite 无数组类型）
                    let labels_json = item
                        .labels
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()
                        .map_err(|e| format!("序列化标签失败: {e}"))?;
                    stmt.execute(params![
                        item.number as i64,
                        item.report_id,
                        item.title,
                        item.state,
                        labels_json,
                        item.issue_url,
                        item.created_at,
                        item.app_version,
                        item.platform,
                        item.realm,
                        item.player_id,
                        item.player_name,
                        fetched_at,
                    ])
                    .map_err(|e| format!("写入 issue_list 失败: {e}"))?;
                }
            }

            tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;
            Ok(())
        })
    }

    /// 按状态筛选分页读取 Issue 列表缓存（created_at 倒序，与远端排序一致）
    ///
    /// 返回 (列表项, 是否还有更多)。state ∈ open / closed / all。
    pub fn list_issues(
        &self,
        state: &str,
        page: u32,
        per_page: u32,
    ) -> Result<(Vec<IssueListItem>, bool), String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let page = page.max(1);
        let per_page = per_page.max(1);
        let offset = ((page - 1) * per_page) as i64;

        // 多取一条判断 has_more，避免再发一次 COUNT 查询
        let mut stmt = conn
            .prepare(
                "SELECT issue_number, report_id, issue_title, state, labels, issue_url,
                        created_at, app_version, platform, realm, player_id, player_name
                 FROM issue_list
                 WHERE (?1 = 'all' OR state = ?1)
                 ORDER BY created_at DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .map_err(|e| format!("查询预编译失败: {e}"))?;

        let rows = stmt
            .query_map(
                params![state, per_page as i64 + 1, offset],
                row_to_issue_list_item,
            )
            .map_err(|e| format!("查询失败: {e}"))?;

        let mut items = Vec::new();
        for r in rows {
            items.push(r.map_err(|e| format!("读取行失败: {e}"))?);
        }
        let has_more = items.len() as u32 > per_page;
        items.truncate(per_page as usize);
        Ok((items, has_more))
    }

    /// 最近一次列表回源时间（全部 issue 中最大的 fetched_at）
    pub fn issues_cached_at(&self) -> Result<Option<String>, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let cached_at: Option<String> = conn
            .query_row("SELECT MAX(fetched_at) FROM issue_list", [], |row| {
                row.get(0)
            })
            .map_err(|e| format!("查询失败: {e}"))?;
        Ok(cached_at)
    }

    /// 缓存中最新的 Issue 创建时间（增量同步水位线）。
    ///
    /// 远端按 created_at 倒序分页，增量同步翻页时一旦页尾时间早于该值，
    /// 即可判定后续页全是已同步过的旧数据而提前停止。空库返回 None（退化为全量）。
    /// 与写入同样校验代际：库已切换返回 None，调用方不能拿旧库的水位线去同步新库。
    pub fn latest_issue_created_at(&self, epoch: u64) -> Result<Option<Option<String>>, String> {
        self.read_at(epoch, |conn| {
            let latest: Option<String> = conn
                .query_row("SELECT MAX(created_at) FROM issue_list", [], |row| {
                    row.get(0)
                })
                .map_err(|e| format!("查询失败: {e}"))?;
            Ok(latest)
        })
    }

    /// 指定 Issue 的创建时间（取自 issue_list 缓存；未缓存返回 None）
    pub fn issue_created_at(&self, issue_number: i32) -> Result<Option<String>, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        conn.query_row(
            "SELECT created_at FROM issue_list WHERE issue_number = ?",
            params![issue_number],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("查询失败: {e}"))
    }

    /// 各状态的 Issue 缓存计数（问题列表 tab 徽标用）。
    /// open/closed 为实际值，all 为两者之和（库内不存"all"状态）。
    pub fn count_issues_by_state(&self) -> Result<IssueCounts, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let mut stmt = conn
            .prepare("SELECT state, COUNT(*) FROM issue_list GROUP BY state")
            .map_err(|e| format!("查询预编译失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| format!("查询失败: {e}"))?;

        let mut counts = IssueCounts::default();
        for r in rows {
            let (state, n) = r.map_err(|e| format!("读取行失败: {e}"))?;
            match state.as_str() {
                "open" => counts.open = n as u32,
                "closed" => counts.closed = n as u32,
                _ => {}
            }
        }
        counts.all = counts.open + counts.closed;
        Ok(counts)
    }

    /// 批量判断 report_id 是否已有下载的上报日志（MCP 远端列表的 downloaded 标记用）
    pub fn reports_exist(&self, report_ids: &[String]) -> Result<Vec<bool>, String> {
        let conn = &self
            .db
            .lock()
            .map_err(|e| format!("数据库锁失败: {e}"))?
            .conn;
        let mut stmt = conn
            .prepare("SELECT 1 FROM reports WHERE report_id = ? LIMIT 1")
            .map_err(|e| format!("查询预编译失败: {e}"))?;
        report_ids
            .iter()
            .map(|rid| {
                stmt.exists(params![rid])
                    .map_err(|e| format!("查询失败: {e}"))
            })
            .collect()
    }

    /// 全量同步收尾：删除本地库中已不在远端的 Issue（远端被删/误同步的脏数据）。
    ///
    /// 全量模式已拉到远端最后一页，本地多出来的必然是远端已删除的，
    /// 留着会让排行榜聚合出幽灵条目。按 issue_number 主键比对。
    /// 返回 None 表示库已切换、未清理——拿旧游戏的远端清单清另一个游戏的库，
    /// 后果比任何一种脏数据都严重。
    pub fn purge_issues_not_in(
        &self,
        epoch: u64,
        remote_numbers: &[u32],
    ) -> Result<Option<(usize, usize)>, String> {
        if remote_numbers.is_empty() {
            // 远端为空却清空本地风险太大（可能是拉取异常），宁可保留
            return Ok(Some((0, 0)));
        }
        self.write_at(epoch, |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| format!("开启事务失败: {e}"))?;

            let local: Vec<i64> = {
                let mut stmt = tx
                    .prepare("SELECT issue_number FROM issue_list")
                    .map_err(|e| format!("查询预编译失败: {e}"))?;
                let rows = stmt
                    .query_map([], |row| row.get::<_, i64>(0))
                    .map_err(|e| format!("查询失败: {e}"))?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("读取行失败: {e}"))?
            };

            let remote: std::collections::HashSet<i64> =
                remote_numbers.iter().map(|&n| n as i64).collect();
            let stale: Vec<i64> = local.into_iter().filter(|n| !remote.contains(n)).collect();

            for number in &stale {
                tx.execute(
                    "DELETE FROM issue_list WHERE issue_number = ?",
                    params![number],
                )
                .map_err(|e| format!("删除过期 Issue #{number} 失败: {e}"))?;
            }
            tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;

            Ok((stale.len(), remote_numbers.len()))
        })
    }

    /// 局部刷新某条 Issue 缓存的 state/labels（操作 Issue 后同步，避免缓存读到旧状态）。
    /// 返回 None 表示库已切换、未更新。
    pub fn patch_issue_state(
        &self,
        epoch: u64,
        issue_number: u32,
        state: Option<&str>,
        labels: Option<&[String]>,
    ) -> Result<Option<()>, String> {
        self.write_at(epoch, |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| format!("开启事务失败: {e}"))?;
            if let Some(new_state) = state {
                tx.execute(
                    "UPDATE issue_list SET state = ? WHERE issue_number = ?",
                    params![new_state, issue_number as i64],
                )
                .map_err(|e| format!("更新 issue 状态失败: {e}"))?;
            }
            if let Some(new_labels) = labels {
                let labels_json = serde_json::to_string(new_labels)
                    .map_err(|e| format!("序列化标签失败: {e}"))?;
                tx.execute(
                    "UPDATE issue_list SET labels = ? WHERE issue_number = ?",
                    params![labels_json, issue_number as i64],
                )
                .map_err(|e| format!("更新 issue 标签失败: {e}"))?;
            }
            tx.commit().map_err(|e| format!("提交事务失败: {e}"))?;
            Ok(())
        })
    }
}

/// 打开数据库连接并完成建表与迁移（[`Cache::open`] 与 [`Cache::reopen`] 共用，
/// 保证启动时打开的库与切换游戏时打开的库经历同一套迁移）
fn init_connection(db_path: &Path) -> Result<Connection, String> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败: {e}"))?;
    }
    let conn = Connection::open(db_path).map_err(|e| format!("打开数据库失败: {e}"))?;

    // 外键约束在 SQLite 里默认关闭且逐连接生效：log_entries.report_id 对 reports
    // 的引用只有在每个连接上都打开才真正被数据库保证
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| format!("启用外键约束失败: {e}"))?;

    conn.execute_batch(include_str!("../../migrations/001_init.sql"))
        .map_err(|e| format!("初始化数据库失败: {e}"))?;
    conn.execute_batch(include_str!("../../migrations/002_issue_list.sql"))
        .map_err(|e| format!("初始化 issue_list 失败: {e}"))?;

    // 增量补列：CREATE TABLE IF NOT EXISTS 对已存在的旧表不生效
    add_column_if_missing(&conn, "reports", "app_name", "TEXT")?;
    add_column_if_missing(&conn, "reports", "screenshot_keys", "TEXT")?;

    // 旧库回填上报时间（幂等，说明见文件内）
    conn.execute_batch(include_str!(
        "../../migrations/003_report_time_backfill.sql"
    ))
    .map_err(|e| format!("回填上报时间失败: {e}"))?;

    Ok(conn)
}

/// 表里是否已有这一列（`PRAGMA table_info` 的第 2 列是列名）
fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("读取 {table} 表结构失败: {e}"))?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("读取 {table} 表结构失败: {e}"))?;
    // 结果先落到局部变量：直接把迭代器链写成块尾表达式的话，其中的临时值晚于
    // 局部变量析构，而它还借着 stmt 与 names（E0597）
    let found = names.filter_map(Result::ok).any(|name| name == column);
    Ok(found)
}

/// 给已存在的旧表补列。先查现有列再 ALTER，不用「ALTER 报错即忽略」——
/// 那会把真正的失败（磁盘满、表损坏）和「列已存在」一起吞掉。
/// 三个参数都是编译期字面量，拼进 SQL 不存在注入面。
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> Result<(), String> {
    if !column_exists(conn, table, column)? {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))
            .map_err(|e| format!("为 {table} 补 {column} 列失败: {e}"))?;
    }
    Ok(())
}

/// rusqlite 行映射到 Report
fn row_to_report(row: &rusqlite::Row) -> rusqlite::Result<Report> {
    let play_time_i: Option<i64> = row.get(7)?;
    // JSON 文本 → key 数组；解析失败降级 None（仅展示增强，不让脏数据阻断读取）
    let screenshot_keys = row
        .get::<_, Option<String>>(9)?
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok());
    let log_count_i: i64 = row.get(11)?;
    Ok(Report {
        report_id: row.get(0)?,
        issue_number: row.get(1)?,
        issue_title: row.get(2)?,
        app_name: row.get(3)?,
        app_version: row.get(4)?,
        platform: row.get(5)?,
        realm: row.get(6)?,
        play_time: play_time_i.map(|v| v as u64),
        user_description: row.get(8)?,
        screenshot_keys,
        report_time: row.get(10)?,
        log_count: log_count_i as usize,
        downloaded_at: row.get(12)?,
    })
}

/// rusqlite 行映射到 IssueListItem（owner/repo 从 issue_url 反推；标签 JSON 解析失败降级 None）
fn row_to_issue_list_item(row: &rusqlite::Row) -> rusqlite::Result<IssueListItem> {
    let labels = row
        .get::<_, Option<String>>(4)?
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok());
    let issue_url: String = row.get(5)?;
    // owner/repo 列表展示用不到，从 URL 提取，取不到时留空
    // URL 形如 https://github.com/{owner}/{repo}/issues/{n}
    let segments: Vec<&str> = issue_url
        .split("github.com/")
        .nth(1)
        .map_or(Vec::new(), |rest| rest.split('/').collect());
    let owner = segments.first().copied().unwrap_or("").to_string();
    let repo = segments.get(1).copied().unwrap_or("").to_string();
    Ok(IssueListItem {
        number: row.get::<_, i64>(0)? as u32,
        report_id: row.get(1)?,
        title: row.get(2).unwrap_or_default(),
        state: row.get(3)?,
        issue_url,
        created_at: row.get(6)?,
        owner,
        repo,
        app_version: row.get(7)?,
        platform: row.get(8)?,
        realm: row.get(9)?,
        labels,
        player_id: row.get(10)?,
        player_name: row.get(11)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧版库（reports 表无 app_name 列）打开时自动迁移，旧数据可读
    #[test]
    fn open_migrates_legacy_db() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("legacy.db");

        // 构造旧 schema（本次扩展之前）
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE reports (
                    report_id TEXT PRIMARY KEY,
                    issue_number INTEGER,
                    issue_title TEXT,
                    app_version TEXT,
                    platform TEXT,
                    realm TEXT,
                    play_time INTEGER,
                    user_description TEXT,
                    report_time TEXT NOT NULL,
                    log_count INTEGER NOT NULL DEFAULT 0,
                    downloaded_at TEXT NOT NULL
                );
                INSERT INTO reports VALUES ('r1', 42, '旧问题', '1.0', 'electron', '筑基期',
                    NULL, NULL, '2026-06-08T14:00:00Z', 2, '2026-06-08T15:00:00Z');",
            )
            .unwrap();
        }

        // 打开 = 执行迁移
        let cache = Cache::open(&db).unwrap();
        let report = cache.get_report("r1").unwrap().unwrap();
        assert_eq!(report.issue_number, Some(42));
        assert_eq!(report.app_name, None); // 新列默认 NULL
        assert_eq!(report.app_version, Some("1.0".to_string()));
    }

    /// app_name 字段读写往返
    #[test]
    fn save_and_read_app_name() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("new.db");
        let cache = Cache::open(&db).unwrap();

        let report = Report {
            report_id: "local-x".to_string(),
            issue_number: None,
            issue_title: Some("starlight-2026-08-11.log".to_string()),
            app_name: Some("starlight".to_string()),
            app_version: None,
            platform: Some("HarmonyOS".to_string()),
            realm: None,
            play_time: None,
            user_description: None,
            screenshot_keys: None,
            report_time: "2026-08-22T10:00:00Z".to_string(),
            log_count: 1,
            downloaded_at: "2026-08-22T10:00:01Z".to_string(),
        };
        let entry = LogEntry {
            timestamp: "2026-08-11T10:30:20.364".to_string(),
            level: LogLevel::Fatal,
            tag: "Player".to_string(),
            message: "boom".to_string(),
            data: None,
        };
        cache.save_report(cache.epoch(), &report, &[entry]).unwrap();

        let loaded = cache.get_report("local-x").unwrap().unwrap();
        assert_eq!(loaded.app_name.as_deref(), Some("starlight"));
        let entries = cache.get_entries("local-x").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, LogLevel::Fatal); // FATAL 级别往返不丢
    }

    /// screenshot_keys 字段读写往返（JSON 文本落库）
    #[test]
    fn save_and_read_screenshot_keys() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("shots.db");
        let cache = Cache::open(&db).unwrap();

        let report = Report {
            report_id: "shot-x".to_string(),
            issue_number: Some(19),
            issue_title: None,
            app_name: None,
            app_version: Some("0.11.9".to_string()),
            platform: Some("electron".to_string()),
            realm: None,
            play_time: None,
            user_description: Some("战斗界面背景颜色异常".to_string()),
            screenshot_keys: Some(vec![
                "screenshots/550e8400-e29b-41d4-a716-446655440000.png".to_string(),
                "screenshots/550e8400-e29b-41d4-a716-446655440000_1.png".to_string(),
            ]),
            report_time: "2026-09-04T11:59:21Z".to_string(),
            log_count: 1,
            downloaded_at: "2026-09-04T12:00:44Z".to_string(),
        };
        cache.save_report(cache.epoch(), &report, &[]).unwrap();

        let loaded = cache.get_report("shot-x").unwrap().unwrap();
        assert_eq!(
            loaded.screenshot_keys,
            Some(vec![
                "screenshots/550e8400-e29b-41d4-a716-446655440000.png".to_string(),
                "screenshots/550e8400-e29b-41d4-a716-446655440000_1.png".to_string(),
            ])
        );
    }

    /// 旧版库（reports 表无 screenshot_keys 列）打开时自动迁移，无截图记录读出 None
    #[test]
    fn open_migrates_screenshot_keys_column() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("legacy2.db");

        // 构造上一版 schema（有 app_name、无 screenshot_keys）
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE reports (
                    report_id TEXT PRIMARY KEY,
                    issue_number INTEGER,
                    issue_title TEXT,
                    app_name TEXT,
                    app_version TEXT,
                    platform TEXT,
                    realm TEXT,
                    play_time INTEGER,
                    user_description TEXT,
                    report_time TEXT NOT NULL,
                    log_count INTEGER NOT NULL DEFAULT 0,
                    downloaded_at TEXT NOT NULL
                );
                INSERT INTO reports VALUES ('r2', NULL, NULL, NULL, NULL, NULL, NULL,
                    NULL, '旧反馈', '2026-06-08T14:00:00Z', 1, '2026-06-08T15:00:00Z');",
            )
            .unwrap();
        }

        let cache = Cache::open(&db).unwrap();
        let report = cache.get_report("r2").unwrap().unwrap();
        assert_eq!(report.user_description.as_deref(), Some("旧反馈"));
        assert_eq!(report.screenshot_keys, None); // 新列默认 NULL → None
    }

    /// issue_list upsert + 分页 + state 筛选
    #[test]
    fn issue_list_upsert_and_query() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("issues.db");
        let cache = Cache::open(&db).unwrap();

        // 空库：无缓存
        assert!(cache.issues_cached_at().unwrap().is_none());
        let (items, has_more) = cache.list_issues("open", 1, 30).unwrap();
        assert!(items.is_empty() && !has_more);

        let item =
            |n: u32, state: &str, created: &str, labels: Option<Vec<String>>| IssueListItem {
                number: n,
                report_id: format!("rid-{n}"),
                title: format!("问题{n}"),
                state: state.to_string(),
                issue_url: format!(
                    "https://github.com/linxunxr/PathofIdleImmortals-bugs/issues/{n}"
                ),
                created_at: created.to_string(),
                owner: "linxunxr".to_string(),
                repo: "PathofIdleImmortals-bugs".to_string(),
                app_version: Some("0.12.2".to_string()),
                platform: Some("electron".to_string()),
                realm: Some("凡人期".to_string()),
                labels,
                player_id: None,
                player_name: None,
            };

        // 乱序写入，验证 created_at 倒序读出
        cache
            .upsert_issues(
                cache.epoch(),
                &[
                    item(
                        1,
                        "open",
                        "2026-09-01T10:00:00Z",
                        Some(vec!["已修复".into()]),
                    ),
                    item(3, "closed", "2026-09-03T10:00:00Z", None),
                    item(2, "open", "2026-09-02T10:00:00Z", None),
                ],
            )
            .unwrap();
        assert!(cache.issues_cached_at().unwrap().is_some());

        let (all, _) = cache.list_issues("all", 1, 30).unwrap();
        let numbers: Vec<u32> = all.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![3, 2, 1]);

        // open 筛选
        let (open, _) = cache.list_issues("open", 1, 30).unwrap();
        let numbers: Vec<u32> = open.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![2, 1]);
        assert_eq!(open[1].labels.as_deref(), Some(&["已修复".to_string()][..]));
        // owner/repo 从 issue_url 反推
        assert_eq!(open[0].owner, "linxunxr");
        assert_eq!(open[0].repo, "PathofIdleImmortals-bugs");

        // 分页：per_page=2 第一页 2 条 + has_more
        let (page1, has_more) = cache.list_issues("all", 1, 2).unwrap();
        assert_eq!(page1.len(), 2);
        assert!(has_more);
        let (page2, has_more) = cache.list_issues("all", 2, 2).unwrap();
        assert_eq!(page2.len(), 1);
        assert!(!has_more);

        // upsert 覆盖：#1 关闭后标签被替换，其余项不变
        cache
            .upsert_issues(
                cache.epoch(),
                &[item(1, "closed", "2026-09-01T10:00:00Z", None)],
            )
            .unwrap();
        let (all, _) = cache.list_issues("all", 1, 30).unwrap();
        assert_eq!(all.len(), 3); // 仍是 3 条，不会重复插入
        let one = all.iter().find(|i| i.number == 1).unwrap();
        assert_eq!(one.state, "closed");
        assert_eq!(one.labels, None);
    }

    /// patch_issue_state 局部刷新 state/labels，不影响其它行
    #[test]
    fn patch_issue_state_updates_row() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("patch.db");
        let cache = Cache::open(&db).unwrap();

        let make = |n: u32| IssueListItem {
            number: n,
            report_id: format!("rid-{n}"),
            title: format!("问题{n}"),
            state: "open".to_string(),
            issue_url: format!("https://github.com/o/r/issues/{n}"),
            created_at: format!("2026-09-0{n}T10:00:00Z"),
            owner: "o".to_string(),
            repo: "r".to_string(),
            app_version: None,
            platform: None,
            realm: None,
            labels: Some(vec!["待验证".into()]),
            player_id: None,
            player_name: None,
        };
        cache
            .upsert_issues(cache.epoch(), &[make(1), make(2)])
            .unwrap();

        // 关闭 #1 并换标签
        cache
            .patch_issue_state(
                cache.epoch(),
                1,
                Some("closed"),
                Some(&["高优先级".to_string()]),
            )
            .unwrap();
        let (all, _) = cache.list_issues("all", 1, 30).unwrap();
        let one = all.iter().find(|i| i.number == 1).unwrap();
        let two = all.iter().find(|i| i.number == 2).unwrap();
        assert_eq!(one.state, "closed");
        assert_eq!(one.labels.as_deref(), Some(&["高优先级".to_string()][..]));
        assert_eq!(two.state, "open"); // 其余行不受影响
        assert_eq!(two.labels.as_deref(), Some(&["待验证".to_string()][..]));

        // 只改 state 时 labels 不动
        cache
            .patch_issue_state(cache.epoch(), 2, Some("closed"), None)
            .unwrap();
        let (all, _) = cache.list_issues("all", 1, 30).unwrap();
        let two = all.iter().find(|i| i.number == 2).unwrap();
        assert_eq!(two.state, "closed");
        assert_eq!(two.labels.as_deref(), Some(&["待验证".to_string()][..]));
    }

    /// 增量水位线：latest_issue_created_at 返回库内最新 created_at，空库为 None
    #[test]
    fn latest_issue_created_at_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("mark.db")).unwrap();

        assert!(cache
            .latest_issue_created_at(cache.epoch())
            .unwrap()
            .unwrap()
            .is_none());

        let item = |n: u32, created: &str| IssueListItem {
            number: n,
            report_id: format!("rid-{n}"),
            title: format!("问题{n}"),
            state: "open".to_string(),
            issue_url: format!("https://github.com/o/r/issues/{n}"),
            created_at: created.to_string(),
            owner: "o".to_string(),
            repo: "r".to_string(),
            app_version: None,
            platform: None,
            realm: None,
            labels: None,
            player_id: None,
            player_name: None,
        };
        cache
            .upsert_issues(
                cache.epoch(),
                &[
                    item(1, "2026-09-01T10:00:00Z"),
                    item(2, "2026-09-05T10:00:00Z"),
                    item(3, "2026-09-03T10:00:00Z"),
                ],
            )
            .unwrap();
        assert_eq!(
            cache
                .latest_issue_created_at(cache.epoch())
                .unwrap()
                .unwrap()
                .as_deref(),
            Some("2026-09-05T10:00:00Z")
        );
    }

    /// 各状态计数：open/closed 实存值，all 为两者之和；未知状态忽略
    #[test]
    fn count_issues_by_state_sums() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("counts.db")).unwrap();

        let item = |n: u32, state: &str| IssueListItem {
            number: n,
            report_id: format!("rid-{n}"),
            title: format!("问题{n}"),
            state: state.to_string(),
            issue_url: format!("https://github.com/o/r/issues/{n}"),
            created_at: format!("2026-09-0{n}T10:00:00Z"),
            owner: "o".to_string(),
            repo: "r".to_string(),
            app_version: None,
            platform: None,
            realm: None,
            labels: None,
            player_id: None,
            player_name: None,
        };

        // 空库全 0
        assert_eq!(cache.count_issues_by_state().unwrap().all, 0);

        cache
            .upsert_issues(
                cache.epoch(),
                &[item(1, "open"), item(2, "open"), item(3, "closed")],
            )
            .unwrap();
        let c = cache.count_issues_by_state().unwrap();
        assert_eq!((c.open, c.closed, c.all), (2, 1, 3));

        // upsert 改状态后计数跟随（#1 关闭）
        cache
            .upsert_issues(cache.epoch(), &[item(1, "closed")])
            .unwrap();
        let c = cache.count_issues_by_state().unwrap();
        assert_eq!((c.open, c.closed, c.all), (1, 2, 3));
    }

    /// reports_exist 批量判断下载状态：空列表/混合存在与不存在均正确
    #[test]
    fn reports_exist_checks_each_id() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("exists.db")).unwrap();

        let report = Report {
            report_id: "rid-1".to_string(),
            issue_number: None,
            issue_title: None,
            app_name: None,
            app_version: None,
            platform: None,
            realm: None,
            play_time: None,
            user_description: None,
            screenshot_keys: None,
            report_time: "2026-09-07T10:00:00Z".to_string(),
            log_count: 0,
            downloaded_at: "2026-09-07T10:00:01Z".to_string(),
        };
        cache.save_report(cache.epoch(), &report, &[]).unwrap();

        assert_eq!(cache.reports_exist(&[]).unwrap(), Vec::<bool>::new());
        assert_eq!(
            cache
                .reports_exist(&["rid-1".into(), "rid-2".into()])
                .unwrap(),
            vec![true, false]
        );
    }

    /// 全量清理：远端不存在的本地条目被删；远端列表为空时不动本地（防误清）
    #[test]
    fn purge_issues_not_in_removes_stale() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("purge.db")).unwrap();

        let item = |n: u32, created: &str| IssueListItem {
            number: n,
            report_id: format!("rid-{n}"),
            title: format!("问题{n}"),
            state: "open".to_string(),
            issue_url: format!("https://github.com/o/r/issues/{n}"),
            created_at: created.to_string(),
            owner: "o".to_string(),
            repo: "r".to_string(),
            app_version: None,
            platform: None,
            realm: None,
            labels: None,
            player_id: None,
            player_name: None,
        };
        cache
            .upsert_issues(
                cache.epoch(),
                &[
                    item(1, "2026-09-01T10:00:00Z"),
                    item(2, "2026-09-02T10:00:00Z"),
                    item(3, "2026-09-03T10:00:00Z"),
                ],
            )
            .unwrap();

        // 远端只剩 #2、#3：#1 被清理
        let (removed, total) = cache
            .purge_issues_not_in(cache.epoch(), &[2, 3])
            .unwrap()
            .unwrap();
        assert_eq!((removed, total), (1, 2));
        let (all, _) = cache.list_issues("all", 1, 30).unwrap();
        let numbers: Vec<u32> = all.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![3, 2]);

        // 远端列表为空：不动本地（拉取异常时宁可保留）
        let (removed, _) = cache
            .purge_issues_not_in(cache.epoch(), &[])
            .unwrap()
            .unwrap();
        assert_eq!(removed, 0);
        let (all, _) = cache.list_issues("all", 1, 30).unwrap();
        assert_eq!(all.len(), 2);
    }

    /// 测试用 IssueListItem（仅编号与创建时间有区分度）
    fn issue(n: u32, created: &str) -> IssueListItem {
        IssueListItem {
            number: n,
            report_id: format!("rid-{n}"),
            title: format!("问题{n}"),
            state: "open".to_string(),
            issue_url: format!("https://github.com/o/r/issues/{n}"),
            created_at: created.to_string(),
            owner: "o".to_string(),
            repo: "r".to_string(),
            app_version: None,
            platform: None,
            realm: None,
            labels: None,
            player_id: None,
            player_name: None,
        }
    }

    /// 测试用的空日志上报
    fn report(id: &str) -> Report {
        Report {
            report_id: id.to_string(),
            issue_number: None,
            issue_title: None,
            app_name: None,
            app_version: None,
            platform: None,
            realm: None,
            play_time: None,
            user_description: None,
            screenshot_keys: None,
            report_time: "2026-09-07T10:00:00Z".to_string(),
            log_count: 0,
            downloaded_at: "2026-09-07T10:00:01Z".to_string(),
        }
    }

    /// 切库后，持有旧代际的写入全部被拒绝：数据不会落进新库，旧库内容也不受影响。
    /// 这是增量同步/批量下载跨 await 落库的防线。
    #[test]
    fn writes_with_stale_epoch_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.db");
        let b = dir.path().join("b.db");
        let cache = Cache::open(&a).unwrap();
        let epoch_a = cache.epoch();
        cache
            .upsert_issues(epoch_a, &[issue(1, "2026-09-01T10:00:00Z")])
            .unwrap();

        cache.reopen(&b).unwrap();
        let epoch_b = cache.epoch();
        assert_ne!(epoch_a, epoch_b);

        // 旧代际：四种写入与水位线读取全部返回 None
        assert_eq!(
            cache
                .upsert_issues(epoch_a, &[issue(2, "2026-09-02T10:00:00Z")])
                .unwrap(),
            None
        );
        assert_eq!(cache.purge_issues_not_in(epoch_a, &[2]).unwrap(), None);
        assert_eq!(
            cache
                .patch_issue_state(epoch_a, 1, Some("closed"), None)
                .unwrap(),
            None
        );
        assert_eq!(
            cache.save_report(epoch_a, &report("r2"), &[]).unwrap(),
            None
        );
        assert_eq!(cache.latest_issue_created_at(epoch_a).unwrap(), None);

        // 新库确实没有被动过；新代际照常写入
        assert!(cache.list_issues("all", 1, 30).unwrap().0.is_empty());
        assert!(cache.get_report("r2").unwrap().is_none());
        assert_eq!(
            cache
                .upsert_issues(epoch_b, &[issue(7, "2026-09-07T10:00:00Z")])
                .unwrap(),
            Some(())
        );

        // 切回旧库：之前写入的数据还在；旧代际不会因为文件相同而复活
        cache.reopen(&a).unwrap();
        let (items, _) = cache.list_issues("all", 1, 30).unwrap();
        let numbers: Vec<u32> = items.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![1]);
        assert!(cache
            .upsert_issues(epoch_a, &[issue(3, "2026-09-03T10:00:00Z")])
            .unwrap()
            .is_none());
    }

    /// 全量同步收尾的清理跨了一次切库：不会拿旧游戏的远端清单去清另一个游戏的库
    #[test]
    fn purge_after_reopen_keeps_new_db() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("a.db")).unwrap();
        let epoch_a = cache.epoch();
        cache
            .upsert_issues(
                epoch_a,
                &[
                    issue(1, "2026-09-01T10:00:00Z"),
                    issue(2, "2026-09-02T10:00:00Z"),
                ],
            )
            .unwrap();

        cache.reopen(&dir.path().join("b.db")).unwrap();
        let epoch_b = cache.epoch();
        cache
            .upsert_issues(
                epoch_b,
                &[
                    issue(8, "2026-09-08T10:00:00Z"),
                    issue(9, "2026-09-09T10:00:00Z"),
                ],
            )
            .unwrap();

        // 旧库的全量同步带着 [1, 2] 收尾：被拒绝，新库的 8、9 都还在
        assert_eq!(cache.purge_issues_not_in(epoch_a, &[1, 2]).unwrap(), None);
        let (items, _) = cache.list_issues("all", 1, 30).unwrap();
        let numbers: Vec<u32> = items.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![9, 8]);
    }

    /// 后台同步去重：同一代库只允许一个在跑，任务结束后可再次登记；
    /// 切库后新一代不受旧任务占用的影响，旧任务结束时也不会误解除新一代的登记
    #[test]
    fn background_sync_is_deduplicated_per_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(Cache::open(&dir.path().join("a.db")).unwrap());
        let epoch = cache.epoch();

        let first = cache.begin_bg_sync(epoch).expect("首次登记应成功");
        assert!(
            cache.begin_bg_sync(epoch).is_none(),
            "同一代库重复登记应被拒绝"
        );
        drop(first);
        let stale = cache.begin_bg_sync(epoch).expect("任务结束后应可重新登记");

        cache.reopen(&dir.path().join("b.db")).unwrap();
        let new_epoch = cache.epoch();
        let current = cache
            .begin_bg_sync(new_epoch)
            .expect("新一代库有自己的名额");
        drop(stale);
        assert!(cache.begin_bg_sync(new_epoch).is_none(), "新一代的登记仍在");
        drop(current);
        assert!(
            cache.begin_bg_sync(new_epoch).is_some(),
            "新一代任务结束后可重新登记"
        );
    }

    /// 外键约束随连接启用：log_entries 不能引用不存在的 report
    #[test]
    fn foreign_keys_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let conn = init_connection(&dir.path().join("fk.db")).unwrap();
        let err = conn
            .execute(
                "INSERT INTO log_entries (report_id, seq, timestamp, level, tag, message)
                 VALUES ('no-such-report', 0, 't', 'INFO', 'a', 'm')",
                [],
            )
            .unwrap_err();
        assert!(err.to_string().contains("FOREIGN KEY"), "实际错误: {err}");
    }

    /// 重复下载同一条上报：日志被整体替换，不残留旧条目。
    /// 开启外键后若仍用 INSERT OR REPLACE，会因删旧行时已有日志引用而失败
    #[test]
    fn resaving_report_replaces_entries() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("resave.db")).unwrap();
        let entry = |msg: &str| LogEntry {
            timestamp: "2026-08-11T10:30:20.364".to_string(),
            level: LogLevel::Info,
            tag: "t".to_string(),
            message: msg.to_string(),
            data: None,
        };

        let mut first = report("r1");
        first.log_count = 2;
        cache
            .save_report(cache.epoch(), &first, &[entry("a"), entry("b")])
            .unwrap()
            .unwrap();

        let mut again = report("r1");
        again.log_count = 1;
        again.issue_title = Some("二次下载".to_string());
        cache
            .save_report(cache.epoch(), &again, &[entry("c")])
            .unwrap()
            .unwrap();

        let entries = cache.get_entries("r1").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].message, "c");
        let loaded = cache.get_report("r1").unwrap().unwrap();
        assert_eq!(loaded.issue_title.as_deref(), Some("二次下载"));
    }

    /// 切库目标打不开时，旧库连接保持可用
    #[test]
    fn failed_reopen_keeps_current_db() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.db");
        let cache = Cache::open(&a).unwrap();
        let epoch = cache.epoch();
        cache
            .upsert_issues(epoch, &[issue(1, "2026-09-01T10:00:00Z")])
            .unwrap();

        // 用一个目录当库文件：SQLite 打不开
        let bad = dir.path().join("blocked.db");
        std::fs::create_dir_all(&bad).unwrap();
        assert!(cache.reopen(&bad).is_err());
        assert_eq!(cache.epoch(), epoch);
        assert_eq!(cache.db_path(), a);
        let (items, _) = cache.list_issues("all", 1, 30).unwrap();
        assert_eq!(items.len(), 1);
    }

    /// 旧库回填上报时间：report_time 等于 downloaded_at 且关联 Issue 已在列表缓存的记录，
    /// 改用 Issue 创建时间；其余记录不动，重开不重复处理
    #[test]
    fn open_backfills_report_time_for_issue_reports() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("legacy3.db");

        // 构造旧版数据：report_time 即下载时刻
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(include_str!("../../migrations/001_init.sql"))
                .unwrap();
            conn.execute_batch(include_str!("../../migrations/002_issue_list.sql"))
                .unwrap();
            conn.execute_batch(
                "INSERT INTO reports (report_id, issue_number, report_time, log_count, downloaded_at)
                 VALUES ('r-issue', 42, '2026-10-01T08:00:00+00:00', 0, '2026-10-01T08:00:00+00:00'),
                        ('r-local', NULL, '2026-10-01T08:00:00+00:00', 0, '2026-10-01T08:00:00+00:00'),
                        ('r-uncached', 7, '2026-10-01T08:00:00+00:00', 0, '2026-10-01T08:00:00+00:00');
                 INSERT INTO issue_list (issue_number, report_id, state, created_at, fetched_at)
                 VALUES (42, 'rid-42', 'open', '2026-09-30T02:00:00Z', '2026-10-01T08:00:00Z');",
            )
            .unwrap();
        }

        let cache = Cache::open(&db).unwrap();
        assert_eq!(
            cache.get_report("r-issue").unwrap().unwrap().report_time,
            "2026-09-30T02:00:00Z"
        );
        // 本地导入与 Issue 尚未缓存的记录保持原值
        assert_eq!(
            cache.get_report("r-local").unwrap().unwrap().report_time,
            "2026-10-01T08:00:00+00:00"
        );
        assert_eq!(
            cache.get_report("r-uncached").unwrap().unwrap().report_time,
            "2026-10-01T08:00:00+00:00"
        );
        assert_eq!(
            cache.issue_created_at(42).unwrap().as_deref(),
            Some("2026-09-30T02:00:00Z")
        );
        assert_eq!(cache.issue_created_at(999).unwrap(), None);

        // Issue 后来进入缓存：下次打开时补上；已回填的不再变动
        cache
            .upsert_issues(cache.epoch(), &[issue(7, "2026-09-29T02:00:00Z")])
            .unwrap();
        cache.reopen(&db).unwrap();
        assert_eq!(
            cache.get_report("r-uncached").unwrap().unwrap().report_time,
            "2026-09-29T02:00:00Z"
        );
        assert_eq!(
            cache.get_report("r-issue").unwrap().unwrap().report_time,
            "2026-09-30T02:00:00Z"
        );
    }
}
