use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// 默认仓库（仅给纯编号输入兜底用，仅用于解析 Issue 编号）
const DEFAULT_OWNER: &str = "linxunxr";
const DEFAULT_REPO: &str = "PathofIdleImmortals-bugs";

/// 从 Issue URL/编号解析出的定位信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedIssue {
    pub owner: String,
    pub repo: String,
    pub number: u32,
}

/// Issue 完整信息
///
/// 注意：owner/repo/title 由 SCF `/issue/:number` 端点返回；
/// `report_id` 是后续下载日志的关键字段。
/// `state` / `labels` 用于分析详情页显示真实状态（需 SCF 端点支持，
/// 旧版 SCF 不返回时走 serde default 降级）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueInfo {
    pub owner: String,
    pub repo: String,
    pub number: u32,
    /// 从 Issue body 解析出的上报编号
    pub report_id: String,
    pub title: String,
    /// Issue 状态：open / closed（SCF 旧版可能不返回，默认空串）
    #[serde(default)]
    pub state: String,
    /// 当前标签列表（SCF 旧版可能不返回，默认空数组）
    #[serde(default)]
    pub labels: Vec<String>,
    /// 上报环境信息（增强项，由 SCF 从 Issue body 环境表格提取，可选）
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub realm: Option<String>,
    /// 用户反馈文本（SCF 从 Issue body「用户描述」小节提取；旧版 SCF 不返回）
    #[serde(default)]
    pub user_description: Option<String>,
    /// 游玩时长（秒，body 环境表格提取，字符串形式；旧版 SCF 不返回）
    #[serde(default)]
    pub play_time: Option<String>,
    /// 玩家身份标识（steam:SteamID64 / device:UUID，反馈排行榜聚合键；老 Issue 无此字段）
    #[serde(default)]
    pub player_id: Option<String>,
    /// 玩家昵称（Steam personaName，仅展示；老 Issue 无此字段）
    #[serde(default)]
    pub player_name: Option<String>,
    /// 反馈截图的 COS key 列表（SCF 从 Issue body「截图附件」小节提取；无截图/旧版 SCF 不返回）
    #[serde(default)]
    pub screenshot_keys: Option<Vec<String>>,
}

/// Issue 列表项（SCF `/issues` 端点返回）
///
/// 与 `IssueInfo` 的区别：列表项额外携带 `state` / `issue_url` / `created_at`，
/// 用于首页列表展示状态与时间。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueListItem {
    pub number: u32,
    pub report_id: String,
    pub title: String,
    /// Issue 状态：open / closed
    pub state: String,
    pub issue_url: String,
    /// 创建时间（ISO 8601）
    pub created_at: String,
    pub owner: String,
    pub repo: String,
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub realm: Option<String>,
    /// 当前标签（操作后更新）
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    /// 玩家身份标识（steam:SteamID64 / device:UUID，反馈排行榜聚合键；老 Issue/老 SCF 无此字段）
    #[serde(default)]
    pub player_id: Option<String>,
    /// 玩家昵称（Steam personaName，仅展示；老 Issue/老 SCF 无此字段）
    #[serde(default)]
    pub player_name: Option<String>,
}

/// SCF `/issues` 端点的完整响应
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueList {
    pub issues: Vec<IssueListItem>,
    pub page: u32,
    pub has_more: bool,
    /// 数据来自本地缓存而非实时回源（命令层填充；SCF 响应无此字段）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_cache: Option<bool>,
    /// 缓存最近一次回源时间（命令层填充；SCF 响应无此字段）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_at: Option<String>,
    /// 回源失败降级返回缓存时的错误说明（数据可能不完整，前端应提示；
    /// 命令层填充；SCF 响应无此字段）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded_error: Option<String>,
}

/// SCF `/issue/:number/action` 端点的响应
///
/// close/reopen 后含 state + labels；comment 后只有 ok；setLabels 后含 labels。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueActionResponse {
    pub ok: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
}

/// Issue URL 正则：https://github.com/{owner}/{repo}/issues/{number}
fn issue_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"github\.com/([^/]+)/([^/]+)/issues/(\d+)").unwrap())
}

/// UUID 正则（用于识别纯 reportId 输入）
fn uuid_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
            .unwrap()
    })
}

/// 解析用户输入（URL / `#42` / `42`）为 Issue 定位信息。
///
/// 注意：纯 reportId 输入不在此处理（由上层直接走下载流程）。
pub fn parse_issue_input(input: &str) -> Result<ParsedIssue, String> {
    let trimmed = input.trim();

    // 1. 完整 URL
    if let Some(caps) = issue_url_re().captures(trimmed) {
        return Ok(ParsedIssue {
            owner: caps[1].to_string(),
            repo: caps[2].to_string(),
            number: caps[3]
                .parse()
                .map_err(|_| "Issue 编号格式错误".to_string())?,
        });
    }

    // 2. #42 或 42
    let num_str = trimmed.trim_start_matches('#');
    if let Ok(num) = num_str.parse::<u32>() {
        if !trimmed.is_empty() {
            return Ok(ParsedIssue {
                owner: DEFAULT_OWNER.to_string(),
                repo: DEFAULT_REPO.to_string(),
                number: num,
            });
        }
    }

    Err(format!("无法解析 Issue 输入: {trimmed}"))
}

/// 判断输入是否为纯 reportId（UUID 形式）
pub fn is_report_id(input: &str) -> bool {
    is_valid_report_id(input.trim())
}

/// 严格的 UUID 校验（8-4-4-4-12 连字符形式）。reportId 会被拼进缓存文件名，
/// 下载前必须过这一道白名单；比 `uuid::Uuid::parse_str` 严——后者还接受
/// `urn:uuid:…`、花括号等写法，不适合当文件名。
pub fn is_valid_report_id(s: &str) -> bool {
    uuid_re().is_match(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_full_url() {
        let r = parse_issue_input("https://github.com/linxunxr/PathofIdleImmortals-bugs/issues/42")
            .unwrap();
        assert_eq!(r.owner, "linxunxr");
        assert_eq!(r.repo, "PathofIdleImmortals-bugs");
        assert_eq!(r.number, 42);
    }

    #[test]
    fn parse_hash_number() {
        let r = parse_issue_input("#41").unwrap();
        assert_eq!(r.number, 41);
        assert_eq!(r.owner, "linxunxr");
    }

    #[test]
    fn parse_plain_number() {
        let r = parse_issue_input("39").unwrap();
        assert_eq!(r.number, 39);
    }

    #[test]
    fn parse_invalid() {
        assert!(parse_issue_input("not an issue").is_err());
    }

    #[test]
    fn detect_report_id() {
        assert!(is_report_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!is_report_id("42"));
        assert!(!is_report_id("https://github.com/x/y/issues/1"));
    }

    /// 会被拼进缓存文件名的 reportId 只放行严格的连字符 UUID
    #[test]
    fn valid_report_id_rejects_path_shaped_input() {
        assert!(is_valid_report_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_valid_report_id("550E8400-E29B-41D4-A716-446655440000"));
        for bad in [
            "../../etc/passwd",
            "550e8400-e29b-41d4-a716-446655440000.gz",
            "550e8400e29b41d4a716446655440000",
            "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
            "{550e8400-e29b-41d4-a716-446655440000}",
            "",
            " 550e8400-e29b-41d4-a716-446655440000",
        ] {
            assert!(!is_valid_report_id(bad), "{bad} 不应通过校验");
        }
    }
}
