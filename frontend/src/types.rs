use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Me {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RoleBrief {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UserDto {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub status: String,
    pub roles: Vec<RoleBrief>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RoleDto {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub is_system: bool,
    pub permissions: Vec<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PermissionDto {
    pub id: i64,
    pub code: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AuditItem {
    pub id: i64,
    pub actor_id: Option<i64>,
    pub actor_name: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub detail: String,
    pub ip: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AuditPage {
    pub items: Vec<AuditItem>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ForgotResp {
    pub ok: bool,
    pub message: String,
    pub reset_token: Option<String>,
}
