//! 纯领域核心：零 IO、强类型。遵循 lyco_dev：newtype 防类型擦除，≤4 字段，结构化错误。

use serde::{Deserialize, Serialize};

/// 目标 AI 工具（含网页 AI）。每个 Provider 的登录方式见 [`LoginKind`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    WorkBuddy,
    Trae,
    Qoder,
    Doubao,
    Qianwen,
    Kimi,
    Zcode,
}

impl Tool {
    pub const ALL: [Tool; 7] = [
        Tool::WorkBuddy, Tool::Trae, Tool::Qoder,
        Tool::Doubao, Tool::Qianwen, Tool::Kimi, Tool::Zcode,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Tool::WorkBuddy => "workbuddy",
            Tool::Trae => "trae",
            Tool::Qoder => "qoder",
            Tool::Doubao => "doubao",
            Tool::Qianwen => "qianwen",
            Tool::Kimi => "kimi",
            Tool::Zcode => "zcode",
        }
    }

    pub fn display(self) -> &'static str {
        match self {
            Tool::WorkBuddy => "WorkBuddy",
            Tool::Trae => "Trae",
            Tool::Qoder => "Qoder",
            Tool::Doubao => "豆包",
            Tool::Qianwen => "千问",
            Tool::Kimi => "Kimi",
            Tool::Zcode => "ZCode",
        }
    }

    /// 宽容解析：中文别名 / 缩写 / 大小写不敏感。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "workbuddy" | "wb" | "codebuddy" => Some(Tool::WorkBuddy),
            "trae" => Some(Tool::Trae),
            "qoder" => Some(Tool::Qoder),
            "doubao" | "db" | "豆包" => Some(Tool::Doubao),
            "qianwen" | "qwen" | "tongyi" | "千问" | "通义" => Some(Tool::Qianwen),
            "kimi" | "moonshot" | "月之暗面" => Some(Tool::Kimi),
            "zcode" | "z-ai" | "zai" | "智谱" => Some(Tool::Zcode),
            _ => None,
        }
    }

    /// 登录通道类型。决定 protocol 层走 API-token 还是 CDP-cookie。
    pub fn login_kind(self) -> LoginKind {
        match self {
            Tool::WorkBuddy => LoginKind::ApiState,
            Tool::Qoder => LoginKind::DevicePkce,
            Tool::Trae => LoginKind::LocalCallback,
            Tool::Doubao | Tool::Qianwen | Tool::Kimi | Tool::Zcode => LoginKind::CdpCookie,
        }
    }
}

/// 登录通道（强类型枚举，禁止用字符串判断流程）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginKind {
    /// API 拿 state → 编码 verificationUri → 轮询 token（WorkBuddy）。
    ApiState,
    /// PKCE 设备授权 → 编码授权页 URL → 轮询 token（Qoder）。
    DevicePkce,
    /// 本地回调 OAuth → 需客户端设备私钥（Trae）。
    LocalCallback,
    /// CDP 驱动网页登录 → 截二维码 / 导 cookies（豆包/千问/Kimi/ZCode）。
    CdpCookie,
}

/// 版本域。每个 Tool × Realm 有独立账号库，禁止交叉写入。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Realm {
    Cn,
    Global,
}

impl Realm {
    pub fn as_str(self) -> &'static str {
        match self { Realm::Cn => "cn", Realm::Global => "global" }
    }
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "global" | "ai" | "intl" | "international" => Realm::Global,
            _ => Realm::Cn,
        }
    }
}

/// 强类型授权 state（newtype）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AuthState(pub String);

/// 授权会话：渲染用的 URI + 轮询凭证（≤4 字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSession {
    pub login_id: String,
    pub auth_state: AuthState,
    pub verification_uri: String,
    pub expires_in: i64,
}

/// PKCE 设备流会话：nonce + verifier 用于轮询（≤4 字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSession {
    pub login_id: String,
    pub nonce: String,
    pub verifier: String,
    pub verification_uri: String,
}

/// 统一登录会话：区分 API-state（state 轮询）与 PKCE（nonce+verifier 轮询）。
/// CLI 一轮 match 处理两种通道，禁止把 verifier 塞进 state 字符串造成类型擦除。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginSession {
    Api(AuthSession),
    Device(DeviceSession),
}

impl LoginSession {
    pub fn verification_uri(&self) -> &str {
        match self { LoginSession::Api(s) => &s.verification_uri, LoginSession::Device(s) => &s.verification_uri }
    }
    pub fn login_id(&self) -> &str {
        match self { LoginSession::Api(s) => &s.login_id, LoginSession::Device(s) => &s.login_id }
    }
    pub fn expires_in(&self) -> i64 { 600 }
}

/// 登录结果账号摘要（≤4 字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountMeta {
    pub uid: String,
    pub nickname: String,
    pub tool: Tool,
    pub realm: Realm,
}

/// 领域错误：结构化、可展示修复提示。
#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error("无效的授权响应：{0}")]
    InvalidAuth(String),
    #[error("登录超时（{0}）")]
    Timeout(String),
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("渲染失败：{0}")]
    Render(String),
    #[error("配置错误：{0}")]
    Config(String),
    #[error("当前环境缺少前置条件：{0}")]
    Precondition(String),
}

pub type Result<T> = std::result::Result<T, SwitchError>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_all_aliases() {
        assert_eq!(Tool::parse("豆包"), Some(Tool::Doubao));
        assert_eq!(Tool::parse("qwen"), Some(Tool::Qianwen));
        assert_eq!(Tool::parse("z-ai"), Some(Tool::Zcode));
        assert_eq!(Tool::parse("WB"), Some(Tool::WorkBuddy));
        assert_eq!(Tool::parse("unknown"), None);
    }
    #[test]
    fn login_kind_mapping() {
        assert_eq!(Tool::WorkBuddy.login_kind(), LoginKind::ApiState);
        assert_eq!(Tool::Qoder.login_kind(), LoginKind::DevicePkce);
        assert_eq!(Tool::Trae.login_kind(), LoginKind::LocalCallback);
        assert_eq!(Tool::Doubao.login_kind(), LoginKind::CdpCookie);
    }
}
