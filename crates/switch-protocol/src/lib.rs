//! 协议适配层：直接调用官方 OAuth API 拿 state/verificationUri，然后轮询 token。
//! 端点来自 BuddySwitch 源码（NextAgentX/qoder-trae-workbuddy-switch）逆向，
//! 已本机实测：POST /v2/plugin/auth/state 返回 { state, authUrl }。

use serde_json::{json, Value};
use switch_core::{AccountMeta, AuthSession, AuthState, Realm, Result, SwitchError, Tool};

/// 一个 realm 的端点差异（≤4 字段），配置外置的强类型镜像。
#[derive(Debug, Clone, Copy)]
pub struct EndpointSpec {
    pub billing_base: &'static str,
    pub api_prefix: &'static str,
    pub platform: &'static str,
    pub timeout_secs: i64,
}

/// 内置兜底端点（生产应来自 providers.toml，此处 POC 内联）。
pub const fn endpoint_spec(tool: Tool, realm: Realm) -> EndpointSpec {
    match (tool, realm) {
        (Tool::WorkBuddy, Realm::Cn) => EndpointSpec {
            billing_base: "https://www.codebuddy.cn",
            api_prefix: "/v2/plugin",
            platform: "workbuddy",
            timeout_secs: 600,
        },
        (Tool::WorkBuddy, Realm::Global) => EndpointSpec {
            billing_base: "https://www.workbuddy.ai",
            api_prefix: "/v2/plugin",
            platform: "workbuddy",
            timeout_secs: 600,
        },
        (Tool::Trae, _) => EndpointSpec {
            billing_base: "https://www.trae.cn",
            api_prefix: "",
            platform: "trae",
            timeout_secs: 600,
        },
        (Tool::Qoder, _) => EndpointSpec {
            billing_base: "https://www.qoder.cn",
            api_prefix: "",
            platform: "qoder",
            timeout_secs: 600,
        },
    }
}

fn post_json(url: &str, body: Value) -> Result<Value> {
    let resp = ureq::post(url)
        .header("User-Agent", "WorkBuddy/5.5.6")
        .header("Content-Type", "application/json")
        .send_json(body)
        .map_err(|e| SwitchError::Network(format!("POST {url}: {e}")))?;
    resp.into_body()
        .read_json::<Value>()
        .map_err(|e| SwitchError::InvalidAuth(format!("响应非 JSON: {e}")))
}

fn get_json(url: &str) -> Result<Value> {
    let resp = ureq::get(url)
        .header("User-Agent", "WorkBuddy/5.5.6")
        .call()
        .map_err(|e| SwitchError::Network(format!("GET {url}: {e}")))?;
    resp.into_body()
        .read_json::<Value>()
        .map_err(|e| SwitchError::InvalidAuth(format!("响应非 JSON: {e}")))
}

/// 发起登录：拿 state + authUrl（即前端 qrcode 库编码的 verificationUri）。
pub fn start(tool: Tool, realm: Realm) -> Result<AuthSession> {
    let spec = endpoint_spec(tool, realm);
    let url = format!(
        "{}{}/auth/state?platform={}",
        spec.billing_base, spec.api_prefix, spec.platform
    );
    let resp = post_json(&url, json!({}))?;
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let state = data
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if state.is_empty() {
        return Err(SwitchError::InvalidAuth(format!(
            "auth/state 缺少 state: {}",
            truncate(&serde_json::to_string(&resp).unwrap_or_default(), 200)
        )));
    }
    let verification_uri = data
        .get("authUrl")
        .or_else(|| data.get("auth_url"))
        .or_else(|| data.get("url"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}/login?state={}", spec.billing_base, state));

    Ok(AuthSession {
        login_id: format!("wb_{}", uuid::Uuid::new_v4().simple()),
        auth_state: AuthState(state),
        verification_uri,
        expires_in: spec.timeout_secs,
    })
}

/// 轮询一次：code=0/200 且有 accessToken 即登录成功。
pub fn poll_once(tool: Tool, realm: Realm, state: &str) -> Result<Option<AccountMeta>> {
    let spec = endpoint_spec(tool, realm);
    let url = format!(
        "{}{}/auth/token?state={}",
        spec.billing_base, spec.api_prefix, state
    );
    let resp = get_json(&url)?;
    let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 && code != 200 {
        return Ok(None);
    }
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let token = data
        .get("accessToken")
        .or_else(|| data.get("access_token"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok(None);
    }
    let account_url = format!(
        "{}{}/login/account?state={}",
        spec.billing_base, spec.api_prefix, state
    );
    let resp = ureq::get(&account_url)
        .header("User-Agent", "WorkBuddy/5.5.6")
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| SwitchError::Network(format!("GET account: {e}")))?;
    let acc = resp.into_body().read_json::<Value>().unwrap_or(json!({}));
    let acc_data = acc.get("data").cloned().unwrap_or_else(|| json!({}));
    Ok(Some(AccountMeta {
        uid: acc_data
            .get("uid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        nickname: acc_data
            .get("nickname")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        realm,
        domain: data
            .get("domain")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    }))
}

fn truncate(s: &str, n: usize) -> &str {
    &s[..s.len().min(n)]
}
