use crate::services::secret::{self, Secret};

/// 凭证类型：SCF API Key
/// kind 字符串：`scfApiKey`（激活镜像）或 `scfApiKey:<profileId>`（指定 profile）
fn parse_secret_kind(kind: &str) -> Result<Secret, String> {
    if kind == "scfApiKey" {
        return Ok(Secret::ScfApiKey);
    }
    if let Some(id) = kind.strip_prefix("scfApiKey:") {
        if !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Ok(Secret::ProfileApiKey(id.to_string()));
        }
    }
    Err(format!("未知凭证类型: {kind}"))
}

/// 保存凭证到系统钥匙串
#[tauri::command]
pub fn set_secret(kind: String, value: String) -> Result<(), String> {
    secret::set(parse_secret_kind(&kind)?, &value)
}

/// 读取凭证（不存在返回空串）
#[tauri::command]
pub fn get_secret(kind: String) -> Result<String, String> {
    secret::get(parse_secret_kind(&kind)?)
}

/// 删除凭证
#[tauri::command]
pub fn delete_secret(kind: String) -> Result<(), String> {
    secret::delete(parse_secret_kind(&kind)?)
}
