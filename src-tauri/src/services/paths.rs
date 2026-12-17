use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 标记文件名：记录当前生效的数据目录绝对路径。
/// 固定存放在系统 app_data_dir 下（小文件，C 盘占用可忽略）。
const MARKER_FILENAME: &str = "data_dir.txt";

/// 解析生效的数据目录。
///
/// 优先级：
/// 1. 标记文件已记录的路径（由安装版广播或用户手动切换写入）→ 直接用
/// 2. exe 同级目录下的 `data/`，且可写 → 用它（绿色便携，跟随安装位置）
/// 3. 系统默认 `app_data_dir`（兜底，如装在 Program Files 无写权限时）
///
/// **标记文件写入规则**：开发构建（调试版）只读取标记、永不自动写入；
/// 标记仅由「安装版运行」或「用户在 UI 手动更改目录」产生。
/// 这样调试版能自动跟随安装版广播的安装路径，又不会反过来污染标记。
pub fn resolve_data_dir(fallback_dir: &Path) -> PathBuf {
    let marker_path = fallback_dir.join(MARKER_FILENAME);

    // 1. 标记文件优先
    if let Ok(recorded) = fs::read_to_string(&marker_path) {
        let recorded = recorded.trim();
        let candidate = PathBuf::from(recorded);
        if candidate.is_dir() && is_writable(&candidate) {
            return candidate;
        }
        // 标记失效（目录被删/无权限）→ 继续探测，后续会重写标记
    }

    // 2. exe 同级 data 目录
    if let Some(exe_data_dir) = exe_sibling_data_dir() {
        if ensure_dir(&exe_data_dir) && is_writable(&exe_data_dir) {
            if !is_dev_build() {
                persist_marker(&marker_path, &exe_data_dir);
            }
            return exe_data_dir;
        }
    }

    // 3. 兜底：系统默认目录（ensure_dir 有建目录的副作用，须先于开发版判断求值）
    if ensure_dir(fallback_dir) && !is_dev_build() {
        persist_marker(&marker_path, fallback_dir);
    }
    fallback_dir.to_path_buf()
}

/// 更改数据目录：迁移旧数据到新目录，更新标记。
///
/// 返回新目录路径。调用方需注意：数据库连接此时不应持有旧库文件。
pub fn change_data_dir(fallback_dir: &Path, new_dir: &Path) -> Result<PathBuf, String> {
    // 新目录必须可创建且可写
    if !ensure_dir(new_dir) {
        return Err(format!("无法创建目录: {}", new_dir.display()));
    }
    if !is_writable(new_dir) {
        return Err(format!("目录不可写: {}", new_dir.display()));
    }

    let marker_path = fallback_dir.join(MARKER_FILENAME);
    let old_dir = fs::read_to_string(&marker_path)
        .ok()
        .and_then(|s| {
            let p = PathBuf::from(s.trim());
            if p.is_dir() {
                Some(p)
            } else {
                None
            }
        })
        .unwrap_or_else(|| resolve_data_dir(fallback_dir));

    // 新目录落在当前数据目录内部时不能迁移：migrate_dir 边遍历源目录边往目标里写，
    // 而目标就在源里面，每写一层就给自己造出一个新的子目录，无限递归到栈溢出——
    // 在目录选择框里选个数据目录下新建的文件夹就能把应用弄崩
    if is_strictly_inside(&old_dir, new_dir) {
        return Err(format!(
            "新目录不能在当前数据目录之内：{}",
            old_dir.display()
        ));
    }

    // 迁移内容（db + cache/*.gz），逐项复制，已存在的目标跳过
    if old_dir != new_dir {
        migrate_dir(&old_dir, new_dir)?;
    }

    persist_marker(&marker_path, new_dir);
    Ok(new_dir.to_path_buf())
}

/// `child` 是否严格位于 `parent` 目录内部（二者是同一目录时为 false）。
/// 比较前都取规范路径，避开 `..`、符号链接与大小写写法上的差异；取不到规范路径时按「不在内部」处理。
fn is_strictly_inside(parent: &Path, child: &Path) -> bool {
    match (parent.canonicalize(), child.canonicalize()) {
        (Ok(parent), Ok(child)) => child.starts_with(&parent) && child != parent,
        _ => false,
    }
}

/// 历史单游戏库 / 默认 profile 的库文件名
pub const DEFAULT_DB_FILE: &str = "lingjian.db";

/// gameId 的合法形式：字母、数字、连字符、下划线，不超过 64 个字符。
/// SCF 的路由规则是 `[a-z][a-z0-9-]*`，这里放得稍宽。
const GAME_ID_MAX_LEN: usize = 64;

/// gameId 是否合法（空串表示「服务端默认游戏」，由调用方先行判空）。
/// 前端 useSettings::isValidGameId 是同一条规则，改这里要同步改。
pub fn is_valid_game_id(game_id: &str) -> bool {
    !game_id.is_empty()
        && game_id.len() <= GAME_ID_MAX_LEN
        && game_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// 按 gameId 得到 SQLite 分库文件名：空（None / 空串 / 纯空白）为历史单游戏库
/// `lingjian.db`，否则 `lingjian-<gameId>.db`。
///
/// gameId 直接拼进文件名，必须是 [`is_valid_game_id`] 认可的形式：
/// 路径分隔符之类的内容会让库文件落到数据目录之外。
///
/// 启动初始化与切换游戏（set_active_game）共用，保证两处对同一个 gameId
/// 落到同一个文件——否则切过去、重启回来会打开不同的库。
pub fn db_file_name(game_id: Option<&str>) -> Result<String, String> {
    let Some(game_id) = game_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_DB_FILE.to_string());
    };
    if !is_valid_game_id(game_id) {
        return Err(format!(
            "游戏 ID「{game_id}」不合法：只能包含字母、数字、连字符和下划线，且不超过 {GAME_ID_MAX_LEN} 个字符"
        ));
    }
    Ok(format!("lingjian-{game_id}.db"))
}

/// exe 同级目录下的 data 子目录
fn exe_sibling_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    Some(exe_dir.join("data"))
}

/// 判断给定 exe 路径是否位于 cargo 输出目录。
///
/// 沿路径分量查找相邻的 `target` + (`debug`|`release`)，命中即为开发构建。
/// 覆盖：`target/debug/x.exe`、`target/release/x.exe`、`target/debug/deps/x-hash.exe`。
/// 要求 `target` 与 `debug`/`release` 相邻，避免安装到名为 target 的文件夹时误判。
fn is_under_cargo_target(exe: &Path) -> bool {
    let components: Vec<_> = exe
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for i in 0..components.len().saturating_sub(1) {
        if components[i] == "target" && matches!(components[i + 1], "debug" | "release") {
            return true;
        }
    }
    false
}

/// 当前运行的是否为开发构建（调试版）。
///
/// 任一命中即判定为开发构建：
/// 1. `cfg!(debug_assertions)` 为 true —— 覆盖 `npm run tauri dev`，且不受自定义 `CARGO_TARGET_DIR` 影响
/// 2. exe 位于 cargo 输出目录 —— 覆盖 `cargo run --release` 等
fn is_dev_build() -> bool {
    cfg!(debug_assertions)
        || std::env::current_exe()
            .map(|exe| is_under_cargo_target(&exe))
            .unwrap_or(false)
}

/// 确保目录存在，返回是否最终可用
fn ensure_dir(dir: &Path) -> bool {
    fs::create_dir_all(dir).is_ok() && dir.is_dir()
}

/// 检测目录是否可写（创建临时文件验证）
fn is_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".write_probe_{}", std::process::id()));
    let writable = fs::File::create(&probe)
        .and_then(|mut f| f.write_all(b"ok"))
        .is_ok();
    let _ = fs::remove_file(&probe);
    writable
}

/// 写入标记文件（失败不致命，下次会重新探测）
fn persist_marker(marker_path: &Path, data_dir: &Path) {
    if let Some(parent) = marker_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = fs::File::create(marker_path) {
        let _ = f.write_all(data_dir.to_string_lossy().as_bytes());
    }
}

/// 递归迁移目录内容（复制，不删除源）
fn migrate_dir(src: &Path, dst: &Path) -> Result<(), String> {
    // change_data_dir 已经拦住「目标在源目录内部」，这里是最后一道防线：
    // 目标根目录若恰好出现在被遍历的源目录里，跳过它，不让复制给自己喂料
    let dst_root = fs::canonicalize(dst).unwrap_or_else(|_| dst.to_path_buf());
    migrate_dir_inner(src, dst, &dst_root)
}

fn migrate_dir_inner(src: &Path, dst: &Path, dst_root: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(src).map_err(|e| format!("读取源目录失败: {e}"))? {
        let entry = entry.map_err(|e| format!("读取条目失败: {e}"))?;
        let from = entry.path();
        if fs::canonicalize(&from).is_ok_and(|canonical| canonical == dst_root) {
            continue;
        }
        let name = entry.file_name();
        let to = dst.join(&name);
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取类型失败: {e}"))?;
        if ft.is_dir() {
            fs::create_dir_all(&to).map_err(|e| format!("创建子目录失败: {e}"))?;
            migrate_dir_inner(&from, &to, dst_root)?;
        } else {
            // 目标已存在则跳过，避免覆盖用户已有数据
            if !to.exists() {
                fs::copy(&from, &to).map_err(|e| format!("复制文件失败: {e}"))?;
            }
        }
    }
    Ok(())
}

/// 计算目录总大小（递归，字节）
pub fn dir_size(dir: &Path) -> u64 {
    fn inner(dir: &Path) -> u64 {
        let mut total = 0;
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        total += inner(&path);
                    } else if ft.is_file() {
                        total += entry.metadata().map(|m| m.len()).unwrap_or(0);
                    }
                }
            }
        }
        total
    }
    if dir.is_dir() {
        inner(dir)
    } else {
        0
    }
}

/// 清空 cache 子目录内容（保留目录本身）
pub fn clear_cache(data_dir: &Path) -> Result<(), String> {
    let cache_dir = data_dir.join("cache");
    if !cache_dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&cache_dir).map_err(|e| format!("读取缓存目录失败: {e}"))? {
        let entry = entry.map_err(|e| format!("读取条目失败: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            fs::remove_dir_all(&path).map_err(|e| format!("删除目录失败: {e}"))?;
        } else {
            fs::remove_file(&path).map_err(|e| format!("删除文件失败: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn is_under_cargo_target_recognizes_dev_paths() {
        // 常规开发构建路径
        assert!(is_under_cargo_target(Path::new(
            "/home/u/proj/target/debug/lingjian"
        )));
        assert!(is_under_cargo_target(Path::new(
            "C:/proj/target/release/lingjian.exe"
        )));
        // deps 子层（测试二进制所在）
        assert!(is_under_cargo_target(Path::new(
            "C:/proj/target/debug/deps/lingjian-abc123.exe"
        )));
    }

    #[test]
    fn is_under_cargo_target_rejects_non_target_paths() {
        // 安装目录（即使含 target 字样但与 debug/release 不相邻）
        assert!(!is_under_cargo_target(Path::new(
            "D:/200software/285Lingjian/灵鉴/灵鉴.exe"
        )));
        // 名为 target 的普通文件夹但不相邻
        assert!(!is_under_cargo_target(Path::new("D:/mytarget/debug/x.exe")));
        // 无 target 分量的路径（如自定义 CARGO_TARGET_DIR 的根 C:/out/debug）严格不命中
        assert!(!is_under_cargo_target(Path::new("C:/out/debug/x.exe")));
        // 无 target 的纯安装路径
        assert!(!is_under_cargo_target(Path::new(
            "C:/Program Files/灵鉴/灵鉴.exe"
        )));
    }

    #[test]
    fn is_dev_build_true_under_cargo_test() {
        // 测试二进制由 cargo 编译到 target/debug/deps/，必为开发构建
        assert!(is_dev_build());
    }

    #[test]
    fn resolve_uses_marker_when_valid() {
        let tmp = tempdir().unwrap();
        let fallback = tmp.path().to_path_buf();
        let recorded = fallback.join("my_data");
        fs::create_dir_all(&recorded).unwrap();

        let marker = fallback.join(MARKER_FILENAME);
        fs::write(&marker, recorded.to_str().unwrap()).unwrap();

        let resolved = resolve_data_dir(&fallback);
        assert_eq!(resolved, recorded);
    }

    #[test]
    fn resolve_falls_back_when_marker_invalid() {
        let tmp = tempdir().unwrap();
        let fallback = tmp.path().to_path_buf();
        let marker = fallback.join(MARKER_FILENAME);
        fs::write(&marker, "/nonexistent/path/xyz").unwrap();

        let resolved = resolve_data_dir(&fallback);
        // 应该是 exe 同级（CI 环境下可能是临时目录）或 fallback，总之是可写目录
        assert!(resolved.is_dir());
        assert!(is_writable(&resolved));
    }

    #[test]
    fn change_dir_migrates_files() {
        let tmp = tempdir().unwrap();
        let fallback = tmp.path().to_path_buf();
        let old = fallback.join("old");
        let new = fallback.join("new");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("lingjian.db"), b"db content").unwrap();
        fs::create_dir_all(old.join("cache")).unwrap();
        fs::write(old.join("cache").join("abc.gz"), b"gz").unwrap();

        // 先标记 old 为当前目录
        let marker = fallback.join(MARKER_FILENAME);
        fs::write(&marker, old.to_str().unwrap()).unwrap();

        let result = change_data_dir(&fallback, &new).unwrap();
        assert_eq!(result, new);
        assert!(new.join("lingjian.db").exists());
        assert!(new.join("cache").join("abc.gz").exists());
    }

    #[test]
    fn change_dir_rejects_directory_inside_current_data_dir() {
        let tmp = tempdir().unwrap();
        let fallback = tmp.path().to_path_buf();
        let old = fallback.join("old");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("lingjian.db"), b"db content").unwrap();
        let marker = fallback.join(MARKER_FILENAME);
        fs::write(&marker, old.to_str().unwrap()).unwrap();

        // 直接子目录与更深的子目录都要拦住：放行的话迁移会递归到栈溢出
        for nested in [old.join("sub"), old.join("a").join("b")] {
            let err = change_data_dir(&fallback, &nested).unwrap_err();
            assert!(err.contains("不能在当前数据目录之内"), "{err}");
        }
        // 标记没被改写，也没有长出嵌套目录
        assert_eq!(fs::read_to_string(&marker).unwrap(), old.to_str().unwrap());
        assert!(!old.join("sub").join("sub").exists());
        assert!(!old.join("a").join("b").join("b").exists());
    }

    #[test]
    fn change_dir_to_same_directory_keeps_working() {
        let tmp = tempdir().unwrap();
        let fallback = tmp.path().to_path_buf();
        let old = fallback.join("old");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("lingjian.db"), b"db content").unwrap();
        fs::write(fallback.join(MARKER_FILENAME), old.to_str().unwrap()).unwrap();

        // 选回当前目录等于没改：不报错，数据原样保留
        let result = change_data_dir(&fallback, &old).unwrap();
        assert_eq!(result, old);
        assert_eq!(fs::read(old.join("lingjian.db")).unwrap(), b"db content");
    }

    #[test]
    fn migrate_dir_skips_destination_inside_source() {
        // 最后一道防线：绕过 change_data_dir 的检查直接调用，也不会把自己复制给自己
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"a").unwrap();
        let dst = src.join("dst");
        fs::create_dir_all(&dst).unwrap();

        migrate_dir(&src, &dst).unwrap();

        assert!(dst.join("a.txt").exists());
        assert!(!dst.join("dst").exists());
    }

    #[test]
    fn db_file_name_follows_game_id() {
        // 空 gameId（历史单游戏 / 默认 profile）落到 lingjian.db
        assert_eq!(db_file_name(None).unwrap(), "lingjian.db");
        assert_eq!(db_file_name(Some("")).unwrap(), "lingjian.db");
        assert_eq!(db_file_name(Some("   ")).unwrap(), "lingjian.db");
        // 非空 gameId 落到独立分库；首尾空白与切换游戏时同样被忽略，
        // 保证启动打开的库与 set_active_game 切到的库是同一个
        assert_eq!(db_file_name(Some("qitide")).unwrap(), "lingjian-qitide.db");
        assert_eq!(
            db_file_name(Some(" qitide ")).unwrap(),
            "lingjian-qitide.db"
        );
        // 允许范围内的全部字符
        assert_eq!(
            db_file_name(Some("Game_01-x")).unwrap(),
            "lingjian-Game_01-x.db"
        );
    }

    /// gameId 会拼进文件名：路径分隔符、`.` 等一律拒绝，避免库文件落到数据目录之外
    #[test]
    fn db_file_name_rejects_unsafe_game_id() {
        for bad in [
            "../../escape",
            "a/b",
            "a\\b",
            "..",
            "a.b",
            "a b",
            "游戏",
            "a:b",
            &"x".repeat(65),
        ] {
            assert!(db_file_name(Some(bad)).is_err(), "{bad:?} 不应通过校验");
        }
        // 恰好 64 个字符可以用
        assert!(db_file_name(Some(&"x".repeat(64))).is_ok());
    }

    #[test]
    fn dir_size_counts_files() {
        let tmp = tempdir().unwrap();
        fs::write(tmp.path().join("a.bin"), vec![0u8; 100]).unwrap();
        fs::create_dir_all(tmp.path().join("sub")).unwrap();
        fs::write(tmp.path().join("sub").join("b.bin"), vec![0u8; 50]).unwrap();
        assert_eq!(dir_size(tmp.path()), 150);
    }

    #[test]
    fn clear_cache_removes_contents() {
        let tmp = tempdir().unwrap();
        let cache = tmp.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("a.gz"), b"x").unwrap();
        fs::write(cache.join("b.gz"), b"y").unwrap();

        clear_cache(tmp.path()).unwrap();
        assert!(cache.is_dir());
        assert!(fs::read_dir(&cache).unwrap().count() == 0);
    }
}
