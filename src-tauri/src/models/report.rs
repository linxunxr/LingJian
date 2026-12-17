use serde::{Deserialize, Serialize};

/// 一次日志上报记录
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// 上报唯一标识（UUID）
    pub report_id: String,
    /// 关联的 GitHub Issue 编号
    pub issue_number: Option<i32>,
    /// 关联的 GitHub Issue 标题
    pub issue_title: Option<String>,
    /// 来源应用名（本地导入的鸿蒙 App 日志标注用；Issue 流程为空）
    pub app_name: Option<String>,
    /// 游戏版本
    pub app_version: Option<String>,
    /// 平台
    pub platform: Option<String>,
    /// 当前境界
    pub realm: Option<String>,
    /// 游玩时长（秒）
    pub play_time: Option<u64>,
    /// 用户问题描述
    pub user_description: Option<String>,
    /// 反馈截图的 COS key 列表（DB 内以 JSON 文本存储；无截图为 None）
    pub screenshot_keys: Option<Vec<String>>,
    /// 上报时间（RFC 3339，UTC）：依次取关联 Issue 的创建时间、日志包顶层的 timestamp、
    /// 最后一条日志的时间，都拿不到时等于 downloaded_at（取值逻辑见 services::report_time）
    pub report_time: String,
    /// 日志条目数
    pub log_count: usize,
    /// 灵鉴下载/导入该日志的时间（RFC 3339，UTC）
    pub downloaded_at: String,
}
