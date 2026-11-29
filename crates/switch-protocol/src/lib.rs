//! 协议适配层：WorkBuddy API-state、Qoder PKCE 设备流。
//! 端点来自 BuddySwitch 源码（NextAgentX/qoder-trae-workbuddy-switch），已核验。

use base64::Engine as _;
use rand_core::RngCore;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use switch_core::{
    AccountMeta, AuthSession, AuthState, DeviceSession, LoginSession, Realm, Result, SwitchError, Tool,
};

const WB_UA: &str = "WorkBuddy/5.5.6";

fn post_json(url: &str, body: Value, ua: &str) -> Result<Value> {
    let resp = ureq::post(url)
        .header("User-Agent", ua)
        .header("Content-Type", "application/json")
        .send_json(body)
        .map_err(|e| SwitchError::Network(format!("POST {url}: {e}")))?;
    resp.into_body().read_json::<Value>()
        .map_err(|e| SwitchError::InvalidAuth(format!("响应非 JSON: {e}")))
}

fn get_json(url: &str, ua: &str) -> Result<Value> {
    let resp = ureq::get(url).header("User-Agent", ua).call()
        .map_err(|e| SwitchError::Network(format!("GET {url}: {e}")))?;
    resp.into_body().read_json::<Value>()
        .map_err(|e| SwitchError::InvalidAuth(format!("响应非 JSON: {e}")))
}

// ---------------------------------------------------------------------------
// WorkBuddy：POST /v2/plugin/auth/state → { state, authUrl }
// ---------------------------------------------------------------------------

fn wb_base(realm: Realm) -> &'static str {
    match realm {
        Realm::Cn => "https://www.codebuddy.cn",
        Realm::Global => "https://www.workbuddy.ai",
    }
}

/// WorkBuddy 发起登录：拿 state + authUrl（前端 qrcode 编码的对象）。
pub fn workbuddy_start(realm: Realm) -> Result<AuthSession> {
    let base = wb_base(realm);
    let url = format!("{base}/v2/plugin/auth/state?platform=workbuddy");
    let resp = post_json(&url, json!({}), WB_UA)?;
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let state = data.get("state").and_then(Value::as_str).unwrap_or("").to_string();
    if state.is_empty() {
        return Err(SwitchError::InvalidAuth("auth/state 缺少 state".to_string()));
    }
    let verification_uri = data
        .get("authUrl").or_else(|| data.get("auth_url")).or_else(|| data.get("url"))
        .and_then(Value::as_str).map(str::to_string)
        .unwrap_or_else(|| format!("{base}/login?state={state}"));
    Ok(AuthSession {
        login_id: format!("wb_{}", uuid::Uuid::new_v4().simple()),
        auth_state: AuthState(state),
        verification_uri,
        expires_in: 600,
    })
}

/// WorkBuddy 轮询：有 accessToken 即成功。
pub fn workbuddy_poll(realm: Realm, state: &str) -> Result<Option<AccountMeta>> {
    let base = wb_base(realm);
    let resp = get_json(&format!("{base}/v2/plugin/auth/token?state={state}"), WB_UA)?;
    let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 && code != 200 { return Ok(None); }
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let token = data.get("accessToken").or_else(|| data.get("access_token"))
        .and_then(Value::as_str).unwrap_or("");
    if token.is_empty() { return Ok(None); }
    let acc = get_json(&format!("{base}/v2/plugin/login/account?state={state}"), WB_UA)?;
    let a = acc.get("data").cloned().unwrap_or_else(|| json!({}));
    Ok(Some(AccountMeta {
        uid: a.get("uid").and_then(Value::as_str).unwrap_or("").to_string(),
        nickname: a.get("nickname").and_then(Value::as_str).unwrap_or("").to_string(),
        tool: Tool::WorkBuddy,
        realm,
    }))
}

// ---------------------------------------------------------------------------
// Qoder：PKCE 设备授权（查表 realm spec）
// ---------------------------------------------------------------------------

struct QoderSpec {
    website: &'static str,
    openapi_base: &'static str,
    client_id: &'static str,
    redirect_uri: &'static str,
    user_agent: &'static str,
    send_redirect_uri: bool,
    nonce_dashed: bool,
}

fn qoder_spec(realm: Realm) -> QoderSpec {
    match realm {
        Realm::Cn => QoderSpec {
            website: "https://qoder.com.cn",
            openapi_base: "https://openapi.qoder.com.cn",
            client_id: "1c5e33e1-364d-4ce6-b02c-acaa81274a5c",
            redirect_uri: "qoder-work-cn://",
            user_agent: "QoderWork/1.1.64",
            send_redirect_uri: true, nonce_dashed: true,
        },
        Realm::Global => QoderSpec {
            website: "https://qoder.com",
            openapi_base: "https://openapi.qoder.sh",
            client_id: "e883ade2-e6e3-4d6d-adf7-f92ceff5fdcb",
            redirect_uri: "qoder://aicoding.aicoding-agent/login-success",
            user_agent: "Qoder/1.1.64",
            send_redirect_uri: false, nonce_dashed: false,
        },
    }
}

const VERIFIER_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

fn pkce_pair() -> (String, String) {
    let mut rng = rand_core::OsRng;
    let mut verifier = String::with_capacity(64);
    let mut buf = [0u8; 64];
    let limit = 256 - (256 % VERIFIER_ALPHABET.len());
    while verifier.len() < 64 {
        rng.fill_bytes(&mut buf);
        for &b in &buf {
            if (b as usize) < limit {
                verifier.push(VERIFIER_ALPHABET[(b as usize) % VERIFIER_ALPHABET.len()] as char);
                if verifier.len() == 64 { break; }
            }
        }
    }
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// Qoder 发起：构造 PKCE 设备授权页 URL（可被终端编码成 QR）。
pub fn qoder_start(realm: Realm, machine_id: &str) -> Result<DeviceSession> {
    let spec = qoder_spec(realm);
    let (verifier, challenge) = pkce_pair();
    let uuid = uuid::Uuid::new_v4();
    let nonce = if spec.nonce_dashed { uuid.to_string() } else { uuid.simple().to_string() };
    let mut query = format!(
        "challenge={challenge}&challenge_method=S256&nonce={nonce}&client_id={}&machine_id={machine_id}",
        spec.client_id
    );
    if spec.send_redirect_uri {
        query.push_str(&format!("&redirect_uri={}", spec.redirect_uri));
    }
    let verification_uri = format!("{}/device/selectAccounts?{query}", spec.website);
    Ok(DeviceSession {
        login_id: format!("qoder_{}", uuid::Uuid::new_v4().simple()),
        nonce, verifier, verification_uri,
    })
}

/// Qoder 轮询设备令牌（严格对齐上游：端点 /api/v1/deviceToken/poll，
/// token 字段 token|device_token，202/404/无 token 均视为 pending）。
pub fn qoder_poll(realm: Realm, s: &DeviceSession) -> Result<Option<AccountMeta>> {
    let spec = qoder_spec(realm);
    let url = format!(
        "{}/api/v1/deviceToken/poll?nonce={}&verifier={}&challenge_method=S256",
        spec.openapi_base, s.nonce, s.verifier
    );
    let resp = match ureq::get(&url)
        .header("User-Agent", spec.user_agent)
        .header("Accept", "application/json, text/plain, */*")
        .call()
    {
        Ok(r) => r,
        // 202/404 = 用户尚未授权；ureq3 将 4xx 转成 StatusCode(u16)。
        Err(ureq::Error::StatusCode(code @ (202 | 404))) => {
            let _ = code;
            return Ok(None);
        }
        Err(ureq::Error::StatusCode(code)) => return Err(SwitchError::Network(format!(
            "Qoder 轮询 HTTP {code}"
        ))),
        Err(e) => return Err(SwitchError::Network(format!("Qoder 轮询: {e}"))),
    };
    let data: Value = resp.into_body().read_json()
        .map_err(|e| SwitchError::InvalidAuth(format!("Qoder 轮询响应非 JSON: {e}")))?;
    let token = data.get("token").or_else(|| data.get("device_token"))
        .and_then(Value::as_str).unwrap_or("");
    if token.is_empty() { return Ok(None); } // 2xx 无 token 仍 pending
    // 拉身份：GET /api/v1/userinfo，Bearer token，字段 id/name
    let acc = ureq::get(&format!("{}/api/v1/userinfo", spec.openapi_base))
        .header("User-Agent", spec.user_agent)
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| SwitchError::Network(format!("Qoder userinfo: {e}")))?;
    let a: Value = acc.into_body().read_json()
        .map_err(|e| SwitchError::InvalidAuth(format!("Qoder userinfo 非 JSON: {e}")))?;
    let uid = a.get("id").map(|v| match v {
        Value::String(t) => t.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }).unwrap_or_default();
    if uid.is_empty() {
        return Err(SwitchError::InvalidAuth("Qoder userinfo 缺少 id，已拒绝写入".to_string()));
    }
    Ok(Some(AccountMeta {
        uid,
        nickname: a.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string(),
        tool: Tool::Qoder,
        realm,
    }))
}

// ---------------------------------------------------------------------------
// 统一入口：按 Tool 分派（CDP/Trae 返回明确的前置条件错误）
// ---------------------------------------------------------------------------

/// 统一的 start：返回待渲染的授权 URI（含完整轮询凭证）。CDP/Trae 走不到这里。
pub fn start(tool: Tool, realm: Realm) -> Result<LoginSession> {
    match tool {
        Tool::WorkBuddy => Ok(LoginSession::Api(workbuddy_start(realm)?)),
        Tool::Qoder => Ok(LoginSession::Device(qoder_start(realm, &default_machine_id())?)),
        Tool::Trae => Err(SwitchError::Precondition(
            "Trae 需要本地设备私钥（icube identity），须在装有 Trae 客户端的机器上走 OAuth；\
             本终端 POC 仅支持 API-state / PKCE 设备流。".to_string(),
        )),
        _ => Err(SwitchError::Precondition(
            format!("{} 是网页 AI，登录走 CDP 驱动（lilyco-webai 的 lwebai），\
                     本 POC 的终端 QR 仅覆盖 API-state / PKCE 设备流。", tool.display()),
        )),
    }
}

/// 统一轮询：按会话类型分派，凭证不丢失。
pub fn poll(tool: Tool, realm: Realm, session: &LoginSession) -> Result<Option<AccountMeta>> {
    match (tool, session) {
        (Tool::WorkBuddy, LoginSession::Api(s)) => workbuddy_poll(realm, &s.auth_state.0),
        (Tool::Qoder, LoginSession::Device(s)) => qoder_poll(realm, s),
        _ => Err(SwitchError::Precondition("工具与会话类型不匹配".to_string())),
    }
}

/// machine_id：优先读官方 CLI 文件，否则生成（POC 简化，仅返回稳定值）。
fn default_machine_id() -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    for p in [format!("{home}/.qoder-cn/.auth/machine_id"), format!("{home}/.qoder/.auth/machine_id")] {
        if let Ok(s) = std::fs::read_to_string(&p) {
            let t = s.trim();
            if !t.is_empty() { return t.to_string(); }
        }
    }
    uuid::Uuid::new_v4().to_string()
}

// ---------------------------------------------------------------------------
// 豆包客户端：抖音 passport QR 登录（BuddySwitch external-gateway 同款客户端通道）
// ---------------------------------------------------------------------------

const DOUBAO_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) DoubaoDesktop/2.32.6 Chrome/147.0.7727.149 Safari/537.36";
const DOUBAO_AID: &str = "497858";

/// 豆包 QR 会话：token + csrf + QR URL + 持久化 agent（cookie jar）。
#[derive(Debug, Clone)]
pub struct DoubaoQrSession {
    pub login_id: String,
    pub token: String,
    pub csrf: String,
    pub verification_uri: String,
    pub agent: ureq::Agent,
}

fn doubao_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(DOUBAO_UA)
        .build()
        .new_agent()
}

/// 豆包发起 QR 登录：csrf → get_qrcode，返回 QR 内容 URL（供终端渲染）。
/// 复用 switch-qrterm 的 decode_png 把 passport 返回的 PNG 解成 URL。
pub fn doubao_qr_start() -> Result<DoubaoQrSession> {
    // ureq Agent 自动管理 cookie（csrf → qrcode → check 需同一会话）
    let agent = doubao_agent();

    // 1) 访问登录页收集基础 cookie
    agent.get("https://www.doubao.com/chat/login").call()
        .map_err(|e| SwitchError::Network(format!("豆包登录页: {e}")))?;

    // 2) csrf token
    let csrf_resp = agent.get(&format!(
        "https://www.doubao.com/passport/safe/csrf_token/?aid={DOUBAO_AID}"
    )).header("Accept", "application/json").call()
        .map_err(|e| SwitchError::Network(format!("豆包 csrf: {e}")))?;
    let csrf_json: Value = csrf_resp.into_body().read_json()
        .map_err(|e| SwitchError::InvalidAuth(format!("豆包 csrf 非 JSON: {e}")))?;
    let csrf = csrf_json.get("data").and_then(|d| d.get("passport_csrf_token"))
        .and_then(Value::as_str).unwrap_or("").to_string();
    if csrf.is_empty() {
        return Err(SwitchError::InvalidAuth("豆包 csrf token 为空".to_string()));
    }

    // 3) get_qrcode → token + base64 PNG
    let next = urlencode("https://www.doubao.com/chat/");
    let qr_resp = agent.get(&format!(
        "https://www.doubao.com/passport/web/get_qrcode/?next={next}&aid={DOUBAO_AID}"
    ))
        .header("x-tt-passport-csrf-token", &csrf)
        .header("Referer", "https://www.doubao.com/chat/login")
        .header("Accept", "application/json")
        .call()
        .map_err(|e| SwitchError::Network(format!("豆包 get_qrcode: {e}")))?;
    let qr_json: Value = qr_resp.into_body().read_json()
        .map_err(|e| SwitchError::InvalidAuth(format!("豆包 qrcode 非 JSON: {e}")))?;
    let data = qr_json.get("data").cloned().unwrap_or_else(|| json!({}));
    let token = data.get("token").and_then(Value::as_str).unwrap_or("").to_string();
    if token.is_empty() {
        return Err(SwitchError::InvalidAuth("豆包 QR token 为空".to_string()));
    }
    let qr_field = data.get("qrcode").and_then(Value::as_str).unwrap_or("");
    let b64 = qr_field.split(',').last().unwrap_or("");
    let png = base64::engine::general_purpose::STANDARD.decode(b64)
        .map_err(|e| SwitchError::Render(format!("豆包 QR base64 解码失败: {e}")))?;
    // 用 rqrr 从 PNG 解出真实登录 URL
    let verification_uri = switch_qrterm::decode_png(&png)?;

    Ok(DoubaoQrSession {
        login_id: format!("doubao_{}", uuid::Uuid::new_v4().simple()),
        token, csrf, verification_uri, agent,
    })
}

/// 豆包轮询一次：check_qrconnect，new/waiting → None，confirmed → Some(cookie)。
/// 返回值为 cookie 字符串（供 doubao2api / 客户端 API 使用）。
pub fn doubao_qr_poll(s: &DoubaoQrSession) -> Result<Option<String>> {
    let next = urlencode("https://www.doubao.com");
    let url = format!(
        "https://www.doubao.com/passport/web/check_qrconnect/?next={next}&token={}&aid={DOUBAO_AID}",
        s.token
    );
    let resp = match s.agent.get(&url)
        .header("x-tt-passport-csrf-token", &s.csrf)
        .header("Accept", "application/json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(202 | 404)) => return Ok(None),
        Err(e) => return Err(SwitchError::Network(format!("豆包 check_qrconnect: {e}"))),
    };
    let body: Value = resp.into_body().read_json()
        .map_err(|e| SwitchError::InvalidAuth(format!("豆包 check 非 JSON: {e}")))?;
    let d = body.get("data").cloned().unwrap_or_else(|| json!({}));
    let status = d.get("status").and_then(Value::as_str).unwrap_or("");
    let code = d.get("error_code").and_then(Value::as_i64)
        .or_else(|| body.get("error_code").and_then(Value::as_i64)).unwrap_or(-1);
    if code != 0 { return Ok(None); }
    match status {
        "new" | "scanned" => Ok(None),
        "confirmed" => {
            let redirect = d.get("redirect_url").and_then(Value::as_str).unwrap_or("");
            if redirect.is_empty() {
                return Err(SwitchError::InvalidAuth("豆包 confirmed 但缺 redirect_url".to_string()));
            }
            // 跟随 redirect，ureq cookie jar 自动累积 sessionid
            s.agent.get(redirect).call()
                .map_err(|e| SwitchError::Network(format!("豆包 redirect: {e}")))?;
            Ok(Some(export_cookies(&s.agent)))
        }
        _ => Ok(None),
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 从 agent 的 cookie jar 导出为 `k=v; k=v` 字符串（供 doubao2api / 客户端 API）。
fn export_cookies(agent: &ureq::Agent) -> String {
    let jar = agent.cookie_jar_lock();
    jar.iter().map(|c| format!("{}={}", c.name(), c.value()))
        .collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_is_valid() {
        let (v, c) = pkce_pair();
        assert_eq!(v.len(), 64);
        assert!(v.chars().all(|ch| VERIFIER_ALPHABET.contains(&(ch as u8))));
        assert!(!c.contains('='), "base64url 去 padding");
        assert_eq!(c.len(), 43);
    }
    #[test]
    fn qoder_urls_differ_by_realm() {
        let cn = qoder_start(Realm::Cn, "m1").unwrap();
        let gl = qoder_start(Realm::Global, "m1").unwrap();
        assert!(cn.verification_uri.contains("qoder.com.cn"));
        assert!(cn.verification_uri.contains("redirect_uri="));
        assert!(gl.verification_uri.contains("qoder.com/"));
        assert!(!gl.verification_uri.contains("redirect_uri="));
    }
}
