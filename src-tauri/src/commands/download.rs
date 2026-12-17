use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tauri::{async_runtime::spawn_blocking, State};

use crate::models::report::Report;
use crate::services::{cache::Cache, downloader};

/// 可选传入的 Issue 元信息（增强项 A：丰富本地 Report 字段）。
///
/// 由前端从 `fetch_issue_info` 的返回值透传过来；纯 reportId 输入时为 None。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueMeta {
    pub issue_number: Option<i32>,
    pub issue_title: Option<String>,
    pub app_version: Option<String>,
    pub platform: Option<String>,
    pub realm: Option<String>,
    /// 用户反馈文本（落库 user_description，分析页展示）
    pub user_description: Option<String>,
    /// 反馈截图 COS key 列表（落库 screenshot_keys，分析页按需拉取展示）
    pub screenshot_keys: Option<Vec<String>>,
    /// 游玩时长秒数（SCF 返回字符串，此处解析为数字落库）
    pub play_time: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadResult {
    pub report_id: String,
    pub log_count: usize,
    pub file_size: u64,
}

/// 下载日志包：解压 → 缓存入库 → 返回摘要
///
/// `report_id` 由前端从 Issue 解析得到或用户直接输入。
/// `issue_meta` 为可选的 Issue 元信息，存在则一并落库（首页列表更友好）。
#[tauri::command]
pub async fn download_log(
    report_id: String,
    scf_url: String,
    api_key: String,
    game_id: Option<String>,
    issue_meta: Option<IssueMeta>,
    state: State<'_, crate::AppState>,
) -> Result<DownloadResult, String> {
    if scf_url.trim().is_empty() || api_key.trim().is_empty() {
        return Err("未配置 SCF 下载端点，请先到设置页填写".to_string());
    }

    let cache_dir = state.cache_dir.clone();
    let http = state.client.clone();
    // 下载与落库之间隔着一次网络往返：绑定到开始时的库，期间切了游戏就不落库
    let epoch = state.cache.epoch();

    // 下载 + 解压（IO 密集）
    let downloaded = downloader::download(
        &scf_url,
        &report_id,
        &api_key,
        &http,
        &cache_dir,
        game_id.as_deref(),
    )
    .await?;
    let downloader::DownloadedLog {
        entries,
        file_size,
        reported_at,
    } = downloaded;
    let log_count = entries.len();

    // 上报时间优先取关联 Issue 的创建时间：/issue 端点不返回它，从列表缓存里查
    let issue_created_at = match issue_meta.as_ref().and_then(|m| m.issue_number) {
        Some(number) => state.cache.issue_created_at(number)?,
        None => None,
    };

    // 构造 Report 并落库（DB 调用走 spawn_blocking）
    let now = chrono::Utc::now().to_rfc3339();
    let report = Report {
        report_id: report_id.clone(),
        issue_number: issue_meta.as_ref().and_then(|m| m.issue_number),
        issue_title: issue_meta.as_ref().and_then(|m| m.issue_title.clone()),
        app_name: None,
        app_version: issue_meta.as_ref().and_then(|m| m.app_version.clone()),
        platform: issue_meta.as_ref().and_then(|m| m.platform.clone()),
        realm: issue_meta.as_ref().and_then(|m| m.realm.clone()),
        play_time: issue_meta.as_ref().and_then(|m| m.play_time),
        user_description: issue_meta.as_ref().and_then(|m| m.user_description.clone()),
        screenshot_keys: issue_meta.as_ref().and_then(|m| m.screenshot_keys.clone()),
        report_time: crate::services::report_time::resolve(
            issue_created_at.as_deref(),
            reported_at.as_deref(),
            &entries,
            &now,
        ),
        log_count,
        downloaded_at: now,
    };

    let cache: std::sync::Arc<Cache> = state.cache.clone();
    let saved = spawn_blocking(move || cache.save_report(epoch, &report, &entries))
        .await
        .map_err(|e| format!("缓存任务失败: {e}"))??;
    // None：下载期间切了游戏，日志不属于当前库
    saved.ok_or_else(|| crate::services::cache::FlowError::StaleDb.to_string())?;

    Ok(DownloadResult {
        report_id,
        log_count,
        file_size,
    })
}

/// 单张反馈截图（data URL 形式，前端 `<img>` 直接消费）
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotPayload {
    /// 截图 COS key（与 IssueMeta.screenshotKeys 元素一致，前端对位）
    pub key: String,
    /// `data:image/png;base64,...`
    pub data_url: String,
    /// 是否命中本地缓存（未发网络请求）
    pub cached: bool,
}

/// 拉取一张反馈截图：本地缓存命中直接返回，否则经 SCF 下载后落缓存。
///
/// 前端详情页逐张调用（单次 IPC 体积可控，单张失败不影响其余）。
#[tauri::command]
pub async fn fetch_screenshot(
    key: String,
    scf_url: String,
    api_key: String,
    game_id: Option<String>,
    state: State<'_, crate::AppState>,
) -> Result<ScreenshotPayload, String> {
    if scf_url.trim().is_empty() || api_key.trim().is_empty() {
        return Err("未配置 SCF 下载端点，请先到设置页填写".to_string());
    }

    let cache_dir = state.cache_dir.clone();
    let http = state.client.clone();
    let (bytes, cached) = downloader::fetch_screenshot_bytes(
        &scf_url,
        &key,
        &api_key,
        &http,
        &cache_dir,
        game_id.as_deref(),
    )
    .await?;

    let data_url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    Ok(ScreenshotPayload {
        key,
        data_url,
        cached,
    })
}
