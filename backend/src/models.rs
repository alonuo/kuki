use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Me {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub permissions: Vec<String>,
    /// 是否拥有系统管理员角色（admin）；非管理员不会在前台看到“管理区域”
    #[serde(default)]
    pub is_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleBrief {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDto {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub status: String,
    pub roles: Vec<RoleBrief>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleDto {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub is_system: bool,
    pub permissions: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionDto {
    pub id: i64,
    pub code: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AuditDto {
    pub id: i64,
    pub actor_id: Option<i64>,
    pub actor_name: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub detail: String,
    pub ip: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudAccountDto {
    pub provider: String,
    pub masked_cookie: String,
    pub updated_at: DateTime<Utc>,
}

/// 数据库中的影视资源行
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MediaRow {
    pub id: i64,
    pub title: String,
    pub category: String,
    pub provider: String,
    pub share_url: String,
    pub access_code: String,
    pub description: String,
    pub poster_url: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 对外返回的影视资源；分享链接与提取码仅对管理员或通过获取接口返回
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaDto {
    pub id: i64,
    pub title: String,
    pub category: String,
    pub provider: String,
    pub description: String,
    pub poster_url: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// 当前用户是否已绑定对应网盘 CK，可调用获取接口
    pub can_fetch: bool,
    /// 当前用户对该资源的接收/观看/清理状态：received / watched / cleaned；未接收为 null
    pub receipt_status: Option<String>,
    /// 已转存到本人网盘时的远端文件名（用于前端展示“播放”按钮）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_code: Option<String>,
}

/// 通过 CK 获取到的资源明文信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FetchResp {
    pub id: i64,
    pub title: String,
    pub provider: String,
    pub share_url: String,
    pub access_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudMountDto {
    pub id: i64,
    pub name: String,
    pub provider: String,
    pub remote_root: String,
    pub mount_path: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
