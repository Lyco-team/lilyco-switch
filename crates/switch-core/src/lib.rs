//! 纯领域核心：零 IO、强类型。仅依赖 serde/thiserror/uuid，编译 < 1s。
//! 遵循 lyco_dev：newtype 防类型擦除，≤4 字段，结构化错误。

use serde::{Deserialize, Serialize};

/// 目标 AI 工具实体。与 region 正交：一个工具可能有 CN/Global 两个 realm。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    WorkBuddy,
    Trae,
    Qoder,
}

impl Tool {
    pub fn as_str(self) -> &'static str {
        match self {
            Tool::WorkBuddy => "workbuddy",
            Tool::Trae => "trae",
            Tool::Qoder => "qoder",
        }
    }
}

/// 版本域。每个 Tool × Realm 有独立的账号库，禁止交叉写入（对齐 BuddySwitch 红线）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Realm {
    Cn,
    Global,
}

impl Realm {
    pub fn as_str(self) -> &'static str {
        match self {
            Realm::Cn => "cn",
            Realm::Global => "global",
        }
    }
}

/// 强类型 state（OAuth 授权会话 id），newtype 防止与 nickname 混淆。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AuthState(pub String);

/// 后端返回的授权会话（≤4 字段）。state 字段直接持有，禁止从 URL 正则提取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSession {
    pub login_id: String,
    pub auth_state: AuthState,
    pub verification_uri: String,
    pub expires_in: i64,
}

/// 登录结果中的账号摘要（≤4 字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountMeta {
    pub uid: String,
    pub nickname: String,
    pub realm: Realm,
    pub domain: String,
}

/// 领域错误：结构化、可展示修复提示（禁止吞错）。
#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error("无效的授权响应：{0}")]
    InvalidAuth(String),
    #[error("登录超时（state={0}）")]
    Timeout(String),
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("渲染失败：{0}")]
    Render(String),
    #[error("配置错误：{0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, SwitchError>;
