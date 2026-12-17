mod commands;
mod mcp;
mod models;
mod services;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::Manager;

use services::cache::Cache;
use services::paths;

use commands::{analyze, download, export_, import, issue, reports, secret, settings, storage};

/// 全局共享的应用状态
pub struct AppState {
    /// 复用的 HTTP 客户端（连接池）
    pub client: reqwest::Client,
    /// SQLite 缓存
    pub cache: Arc<Cache>,
    /// 日志 .gz 缓存目录
    pub cache_dir: PathBuf,
    /// 当前生效的数据目录（db + cache 所在）
    pub data_dir: PathBuf,
    /// 系统默认目录（标记文件存放处，用于目录切换）
    pub fallback_dir: PathBuf,
}

/// 装配全局状态；任一步失败返回带路径上下文的错误信息
fn init_state(app: &tauri::App) -> Result<AppState, String> {
    // 系统默认目录（C 盘），仅用于存放 data_dir.txt 标记文件
    let fallback_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{e}"))?;
    std::fs::create_dir_all(&fallback_dir)
        .map_err(|e| format!("无法创建应用目录（{}）：{e}", fallback_dir.display()))?;

    // 解析生效数据目录：优先 exe 同级 data/，无写权限则降级到 fallback
    let data_dir = paths::resolve_data_dir(&fallback_dir);
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("无法创建数据目录（{}）：{e}", data_dir.display()))?;

    let cache_dir = data_dir.join("cache");
    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("无法创建缓存目录（{}）：{e}", cache_dir.display()))?;

    // 按激活 profile 打开对应分库。镜像键 activeGameId 由前端切游戏时写入；
    // 不能在这里固定开默认库再等前端切——MCP server 在本函数返回后随即启动，
    // 那段窗口里进来的请求会落到错误的库。
    let game_id = mcp::read_active_game_id(app.handle());
    let file_name = match paths::db_file_name(game_id.as_deref()) {
        Ok(file_name) => file_name,
        // 存量设置里的 gameId 不合法（拼不进文件名，不可能有对应的库）：退回默认库启动。
        // 设置页会拦住新的非法输入，这里只是兜底，不让应用起不来
        Err(e) => {
            log::warn!("{e}，本次使用默认数据库");
            paths::DEFAULT_DB_FILE.to_string()
        }
    };
    let db_path = data_dir.join(file_name);
    let cache = Cache::open(&db_path)
        .map_err(|e| format!("无法打开数据库（{}）：{e}", db_path.display()))?;

    let client = reqwest::Client::builder()
        .user_agent(format!("LingJian/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("无法创建 HTTP 客户端：{e}"))?;

    Ok(AppState {
        client,
        cache: Arc::new(cache),
        cache_dir,
        data_dir,
        fallback_dir,
    })
}

/// 启动致命错误：弹错误提示框，用户关闭后退出应用。
/// 不能用 expect/panic——GUI 进程 panic 只会白屏，用户看不到原因；
/// 弹窗任务要等事件循环启动后才显示，因此 setup 仍返回 Ok 让主循环跑起来。
fn fatal(app: &tauri::AppHandle, msg: String) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    let handle = app.clone();
    app.dialog()
        .message(msg)
        .title("灵鉴启动失败")
        .kind(MessageDialogKind::Error)
        .show(move |_| handle.exit(1));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            match init_state(app) {
                Ok(state) => {
                    app.manage(state);
                    // MCP server 启动失败不阻断应用，仅记录（设置页可查看状态重试）
                    if let Err(e) = mcp::apply_config(app.handle()) {
                        log::warn!("[mcp] 启动失败: {e}");
                    }
                }
                Err(msg) => fatal(app.handle(), msg),
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            issue::parse_issue_url,
            issue::fetch_issue_info,
            issue::list_issues,
            issue::issue_counts,
            issue::download_missing_reports,
            issue::act_on_issue,
            issue::is_report_id_input,
            download::download_log,
            download::fetch_screenshot,
            import::import_log_file,
            analyze::analyze_log,
            reports::list_recent_reports,
            reports::get_report,
            export_::export_report,
            export_::save_text_file,
            secret::set_secret,
            secret::get_secret,
            settings::test_scf_endpoint,
            settings::migrate_api_key,
            commands::mcp::mcp_set_config,
            commands::mcp::mcp_status,
            storage::set_active_game,
            storage::get_storage_info,
            storage::change_data_dir,
            storage::clear_cache,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod command_acl_sync {
    //! 命令登记的同步检查。
    //!
    //! build.rs 登记了应用清单之后，一个命令要对主窗口可用，必须同时出现在四处：
    //! `#[tauri::command]` 函数、generate_handler!、AppManifest::commands、
    //! capabilities/default.json 的 `allow-<命令名>`。漏掉任何一处都要等界面点到
    //! 才报 `Command X not allowed by ACL`（或命令不存在），cargo test 走不到那里，
    //! 所以这里直接扫源码比对。

    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    use regex::Regex;

    type Names = BTreeSet<String>;

    const BUILD_RS: &str = include_str!("../build.rs");
    const CAPABILITY: &str = include_str!("../capabilities/default.json");
    /// 本文件自身，读 generate_handler! 的注册表
    const LIB_RS: &str = include_str!("lib.rs");

    /// `left` 里有而 `right` 里没有的，拼成可读的差异
    fn missing(what: &str, left: &Names, right: &Names) -> Vec<String> {
        left.difference(right)
            .map(|name| format!("「{what}」缺少 {name}"))
            .collect()
    }

    /// commands/*.rs 里所有带 #[tauri::command] 的函数名
    fn defined_commands() -> Names {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let re = Regex::new(
            r#"(?s)#\[tauri::command\]\s*(?:#\[[^\]]*\]\s*)*(?:pub\s+)?(?:async\s+)?fn\s+([a-z_0-9]+)"#,
        )
        .expect("内置正则必然合法");
        let mut names = Names::new();
        for entry in fs::read_dir(&dir).expect("读取 commands 目录失败") {
            let path = entry.expect("读取 commands 目录条目失败").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = fs::read_to_string(&path).expect("读取命令源码失败");
            names.extend(re.captures_iter(&text).map(|c| c[1].to_string()));
        }
        names
    }

    /// `text` 中 `open` 之后到首个 `]` 之间的内容
    fn bracketed<'a>(text: &'a str, open: &str) -> &'a str {
        let start = text.find(open).expect("源码里找不到登记块") + open.len();
        let end = start + text[start..].find(']').expect("登记块没有闭合");
        &text[start..end]
    }

    /// generate_handler![...] 里注册的命令名（取每项路径的最后一段）
    fn registered_commands() -> Names {
        bracketed(LIB_RS, "tauri::generate_handler![")
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(|item| {
                item.rsplit("::")
                    .next()
                    .expect("注册项没有命令名")
                    .to_string()
            })
            .collect()
    }

    /// build.rs 的 AppManifest::commands 里登记的命令名
    fn manifest_commands() -> Names {
        let re = Regex::new(r#"([a-z_0-9]+)""#).expect("内置正则必然合法");
        re.captures_iter(bracketed(BUILD_RS, ".commands(&["))
            .map(|c| c[1].to_string())
            .collect()
    }

    /// capability 里放行的应用命令（allow-<连字符名> 还原成函数名）
    fn allowed_commands() -> Names {
        let json: serde_json::Value =
            serde_json::from_str(CAPABILITY).expect("capability 不是合法 JSON");
        json["permissions"]
            .as_array()
            .expect("capability 缺少 permissions 数组")
            .iter()
            .filter_map(|value| value.as_str())
            .filter_map(|permission| permission.strip_prefix("allow-"))
            .map(|slug| slug.replace('-', "_"))
            .collect()
    }

    /// 前端源码里 invoke('命令名') 的全集；单独构建 crate 时没有前端目录，返回 None
    fn frontend_invokes() -> Option<Names> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src");
        if !root.is_dir() {
            return None;
        }
        let mut names = Names::new();
        collect_invokes(&root, &mut names);
        Some(names)
    }

    fn collect_invokes(dir: &Path, names: &mut Names) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let re = Regex::new(r#"invoke\s*(?:<[^<>]*>)?\s*\(\s*['"]([a-z_0-9]+)['"]"#)
            .expect("内置正则必然合法");
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_invokes(&path, names);
                continue;
            }
            // 测试文件里的 invoke 是桩，不代表界面真的会调用
            let is_source = matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("ts" | "vue")
            ) && !path.to_string_lossy().ends_with(".test.ts");
            if !is_source {
                continue;
            }
            let text = fs::read_to_string(&path).expect("读取前端源码失败");
            names.extend(re.captures_iter(&text).map(|c| c[1].to_string()));
        }
    }

    #[test]
    fn handler_registers_every_command_and_nothing_else() {
        let defined = defined_commands();
        assert!(
            !defined.is_empty(),
            "没有扫描到任何 #[tauri::command]，扫描逻辑可能失效"
        );
        let registered = registered_commands();
        let mut diff = missing("generate_handler!", &defined, &registered);
        diff.extend(missing("commands/*.rs", &registered, &defined));
        assert!(diff.is_empty(), "{}", diff.join("；"));
    }

    #[test]
    fn manifest_and_capability_cover_exactly_the_registered_commands() {
        let registered = registered_commands();
        for (what, names) in [
            ("build.rs 的 AppManifest::commands", manifest_commands()),
            ("capability 的 allow-*", allowed_commands()),
        ] {
            let mut diff = missing(what, &registered, &names);
            diff.extend(missing("generate_handler!", &names, &registered));
            assert!(diff.is_empty(), "{}", diff.join("；"));
        }
    }

    #[test]
    fn frontend_never_invokes_a_command_the_window_cannot_call() {
        let Some(invoked) = frontend_invokes() else {
            return;
        };
        assert!(
            !invoked.is_empty(),
            "没有扫描到任何 invoke，扫描逻辑可能失效"
        );
        let diff = missing("capability 的 allow-*", &invoked, &allowed_commands());
        assert!(diff.is_empty(), "{}", diff.join("；"));
    }
}
