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
const DOUBAO_BASE: &str = "https://www.doubao.com";

/// 客户端 API 配置：可注入 base URL（测试用 mock server，生产用真实域名）。
/// ≤4 字段，零信任：base 必须 https 或显式测试 http。
#[derive(Debug, Clone)]
pub struct DoubaoClientConfig {
    pub base: String,
    pub aid: String,
    pub user_agent: String,
}

impl Default for DoubaoClientConfig {
    fn default() -> Self {
        Self {
            base: DOUBAO_BASE.to_string(),
            aid: DOUBAO_AID.to_string(),
            user_agent: DOUBAO_UA.to_string(),
        }
    }
}

/// 豆包 QR 会话：token + csrf + QR URL + 持久化 agent + 配置（≤5，配置是引用不额外 IO）。
#[derive(Debug, Clone)]
pub struct DoubaoQrSession {
    pub login_id: String,
    pub token: String,
    pub csrf: String,
    pub verification_uri: String,
    pub agent: ureq::Agent,
    pub config: DoubaoClientConfig,
}

fn doubao_agent(ua: &str) -> ureq::Agent {
    ureq::Agent::config_builder().user_agent(ua).build().new_agent()
}

/// 豆包发起 QR 登录：csrf → get_qrcode，返回 QR 内容 URL（供终端渲染）。
/// 复用 switch-qrterm 的 decode_png 把 passport 返回的 PNG 解成 URL。
/// 生产调用 `doubao_qr_start()`；测试用 `doubao_qr_start_with(cfg)` 指向 mock。
pub fn doubao_qr_start() -> Result<DoubaoQrSession> {
    doubao_qr_start_with(DoubaoClientConfig::default())
}

pub fn doubao_qr_start_with(cfg: DoubaoClientConfig) -> Result<DoubaoQrSession> {
    let agent = doubao_agent(&cfg.user_agent);
    // 1) 访问首页收集 ttwid —— 关键：豆包首页 302（TLB 网关），必须跟随重定向
    // 才能拿到 ttwid。没有 ttwid，手机扫码状态无法与 check_qrconnect 的 token
    // 关联 → 轮询永远 new → 超时（真机"扫码成功却无提示"的根因）。
    // ureq 默认跟随重定向，访问根路径即可（Python 参考实现同款）。
    agent.get(&format!("{}/", cfg.base)).call()
        .map_err(|e| SwitchError::Network(format!("豆包首页: {e}")))?;
    // 再访问登录页补充 cookie（csrf 等）
    agent.get(&format!("{}/chat/login", cfg.base)).call()
        .map_err(|e| SwitchError::Network(format!("豆包登录页: {e}")))?;
    // 2) csrf token
    let csrf_resp = agent.get(&format!(
        "{}/passport/safe/csrf_token/?aid={}", cfg.base, cfg.aid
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
    let next = urlencode(&format!("{}/chat/", cfg.base));
    let qr_resp = agent.get(&format!(
        "{}/passport/web/get_qrcode/?next={next}&aid={}", cfg.base, cfg.aid
    ))
        .header("x-tt-passport-csrf-token", &csrf)
        .header("Referer", &format!("{}/chat/login", cfg.base))
        .header("Accept", "application/json")
        .call()
        .map_err(|e| SwitchError::Network(format!("豆包 get_qrcode: {e}")))?;
    let qr_json: Value = qr_resp.into_body().read_json()
        .map_err(|e| SwitchError::InvalidAuth(format!("豆包 qrcode 非 JSON: {e}")))?;
    let (token, png) = parse_qrcode_response(&qr_json)?;
    let verification_uri = switch_qrterm::decode_png(&png)?;
    Ok(DoubaoQrSession {
        login_id: format!("doubao_{}", uuid::Uuid::new_v4().simple()),
        token, csrf, verification_uri, agent, config: cfg,
    })
}

/// 纯解析：从 get_qrcode 响应提取 token + PNG 字节（无 IO，可单测）。
fn parse_qrcode_response(resp: &Value) -> Result<(String, Vec<u8>)> {
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let token = data.get("token").and_then(Value::as_str).unwrap_or("").to_string();
    if token.is_empty() {
        return Err(SwitchError::InvalidAuth("豆包 QR token 为空".to_string()));
    }
    let qr_field = data.get("qrcode").and_then(Value::as_str).unwrap_or("");
    let b64 = qr_field.split(',').last().unwrap_or("");
    let png = base64::engine::general_purpose::STANDARD.decode(b64)
        .map_err(|e| SwitchError::Render(format!("豆包 QR base64 解码失败: {e}")))?;
    Ok((token, png))
}

/// 纯解析：check_qrconnect 响应 → 状态（无 IO，可单测）。
/// 对齐 doubao2api/qr_login.py：confirmed 本身就是成功，redirect_url 可选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrConnectState {
    Pending,                          // new / scanned / error_code != 0 / message != success
    Confirmed(Option<String>),        // 已确认；Some=需跟随的 redirect_url，None=直接用当前 cookie
    Expired,                          // description 含 expired/过期
}

fn parse_check_response(body: &Value) -> QrConnectState {
    let d = body.get("data").cloned().unwrap_or_else(|| json!({}));
    let code = d.get("error_code").and_then(Value::as_i64)
        .or_else(|| body.get("error_code").and_then(Value::as_i64)).unwrap_or(-1);
    let desc = d.get("description").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    if desc.contains("expired") || desc.contains("过期") {
        return QrConnectState::Expired;
    }
    if code != 0 { return QrConnectState::Pending; }
    // Python 参考实现额外要求顶层 message == success（缺省视为成功，兼容字段缺失的响应）
    if let Some(msg) = body.get("message").and_then(Value::as_str) {
        if msg != "success" { return QrConnectState::Pending; }
    }
    match d.get("status").and_then(Value::as_str).unwrap_or("") {
        // 关键修复：confirmed 不要求 redirect_url —— 真机扫码成功但 redirect 为空时
        // 也必须判定为成功（此前因此一直 Pending，用户看到"扫码成功却无提示"）。
        "confirmed" => {
            let redirect = d.get("redirect_url").and_then(Value::as_str)
                .filter(|s| !s.is_empty()).map(str::to_string);
            QrConnectState::Confirmed(redirect)
        }
        _ => QrConnectState::Pending, // new / scanned / 其它
    }
}

/// 豆包轮询一次：check_qrconnect，new/waiting → None，confirmed → Some(cookie)。
/// 返回值为 cookie 字符串（供 doubao2api / 客户端 API 使用）。
pub fn doubao_qr_poll(s: &DoubaoQrSession) -> Result<Option<String>> {
    let next = urlencode(&s.config.base);
    let url = format!(
        "{}/passport/web/check_qrconnect/?next={next}&token={}&aid={}",
        s.config.base, s.token, s.config.aid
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
    // 调试开关：LILYCO_DEBUG=1 时打印原始响应，用于真机排查扫码不成功问题
    if std::env::var_os("LILYCO_DEBUG").is_some() {
        eprintln!("[DEBUG check_qrconnect] {}", serde_json::to_string(&body).unwrap_or_default());
    }
    match parse_check_response(&body) {
        QrConnectState::Pending | QrConnectState::Expired => Ok(None),
        QrConnectState::Confirmed(redirect) => {
            // confirmed 即成功；redirect 可选（真机可能为空）。
            // 先导出当前 cookie jar（check_qrconnect 响应可能已 Set-Cookie sessionid）。
            if let Some(redirect) = redirect {
                // 跟随 redirect，ureq cookie jar 自动累积 sessionid。
                // 兼容相对路径（拼接 base）。
                let redirect_url = if redirect.starts_with("http://") || redirect.starts_with("https://") {
                    redirect
                } else {
                    format!("{}{}", s.config.base, redirect)
                };
                s.agent.get(&redirect_url).call()
                    .map_err(|e| SwitchError::Network(format!("豆包 redirect: {e}")))?;
            }
            let cookie = export_cookies(&s.agent);
            if std::env::var_os("LILYCO_DEBUG").is_some() {
                eprintln!("[DEBUG confirmed cookies] {cookie}");
            }
            if !cookie.contains("sessionid=") {
                return Err(SwitchError::InvalidAuth(
                    "豆包 confirmed 但 cookie 中缺 sessionid（可能 redirect 未携带登录态）".to_string()
                ));
            }
            Ok(Some(cookie))
        }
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
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    // ---------- 既有测试 ----------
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

    // ---------- 纯解析：check_qrconnect 全状态 ----------
    #[test]
    fn parse_check_pending_states() {
        // new / scanned / 其它状态都是 pending
        for status in ["new", "scanned", "", "unknown"] {
            let body = json!({"data": {"status": status, "error_code": 0}});
            assert_eq!(parse_check_response(&body), QrConnectState::Pending, "status={status}");
        }
        // error_code != 0 → pending（等待/未授权）
        let body = json!({"data": {"status": "new", "error_code": 40001}});
        assert_eq!(parse_check_response(&body), QrConnectState::Pending);
    }

    #[test]
    fn parse_check_confirmed_with_redirect() {
        let body = json!({"data": {
            "status": "confirmed", "error_code": 0,
            "redirect_url": "https://www.doubao.com/flow-account/callback?code=abc"
        }});
        assert_eq!(
            parse_check_response(&body),
            QrConnectState::Confirmed(Some("https://www.doubao.com/flow-account/callback?code=abc".to_string()))
        );
    }

    #[test]
    fn parse_check_confirmed_without_redirect_is_success() {
        // 关键回归：真机扫码成功后 redirect_url 可能为空 —— 不能判为 Pending，
        // 否则 CLI 一直转圈、用户看到"扫码成功却无提示"。
        let body = json!({"data": {"status": "confirmed", "error_code": 0}});
        assert_eq!(parse_check_response(&body), QrConnectState::Confirmed(None));
    }

    #[test]
    fn parse_check_message_not_success_is_pending() {
        // 对齐 Python：顶层 message != success 视为未确认
        let body = json!({"message": "fail", "data": {"status": "confirmed", "error_code": 0}});
        assert_eq!(parse_check_response(&body), QrConnectState::Pending);
    }

    #[test]
    fn parse_check_expired_states() {
        for desc in ["QRCode expired", "二维码已过期"] {
            let body = json!({"data": {"status": "new", "error_code": 0, "description": desc}});
            assert_eq!(parse_check_response(&body), QrConnectState::Expired, "desc={desc}");
        }
    }

    // ---------- 纯解析：get_qrcode ----------
    #[test]
    fn parse_qrcode_response_ok() {
        let png = switch_qrterm::encode_png("https://www.doubao.com/scan-login?token=abc").unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let resp = json!({"data": {"token": "tok123", "qrcode": format!("data:image/png;base64,{b64}")}});
        let (token, decoded_png) = parse_qrcode_response(&resp).unwrap();
        assert_eq!(token, "tok123");
        assert_eq!(decoded_png, png);
        // 解码闭环：PNG → URL
        let url = switch_qrterm::decode_png(&decoded_png).unwrap();
        assert!(url.contains("token=abc"));
    }

    #[test]
    fn parse_qrcode_response_missing_token_rejected() {
        let resp = json!({"data": {"qrcode": "data:image/png;base64,AAAA"}});
        assert!(parse_qrcode_response(&resp).is_err(), "缺 token 必须拒绝");
    }

    #[test]
    fn parse_qrcode_response_bad_base64_rejected() {
        let resp = json!({"data": {"token": "t", "qrcode": "data:image/png;base64,@@@notbase64"}});
        assert!(parse_qrcode_response(&resp).is_err());
    }

    #[test]
    fn urlencode_percent_encoding() {
        assert_eq!(urlencode("https://a b/c"), "https%3A%2F%2Fa%20b%2Fc");
        assert_eq!(urlencode("abc-_.~012"), "abc-_.~012"); // unreserved 不编码
    }

    // ---------- mock server：完整客户端 API 链路 ----------
    /// 极简 mock HTTP server：按请求路径路由，返回自带状态序列。
    fn spawn_mock(seq: Vec<Value>, redirect_cookie: &'static str) -> (String, mpsc::Sender<()>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let (tx, rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let mut poll_index = 0usize;
            loop {
                if rx.try_recv().is_ok() { break; }
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");

                let (status_line, body, extra) = if path.contains("/passport/safe/csrf_token/") {
                    ("HTTP/1.1 200 OK", json!({"data": {"passport_csrf_token": "csrf-mock"}}).to_string(), "")
                } else if path.contains("/passport/web/get_qrcode/") {
                    let png = switch_qrterm::encode_png("https://www.doubao.com/scan-login?token=mocktoken").unwrap();
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
                    ("HTTP/1.1 200 OK", json!({"data": {
                        "token": "mocktoken", "qrcode": format!("data:image/png;base64,{b64}")
                    }}).to_string(), "")
                } else if path.contains("/passport/web/check_qrconnect/") {
                    let v = seq.get(poll_index).cloned().unwrap_or_else(|| json!({"data": {"status": "new", "error_code": 0}}));
                    poll_index += 1;
                    ("HTTP/1.1 200 OK", v.to_string(), "")
                } else if path.contains("/callback") || path.contains("/flow-account") {
                    // redirect：返回 Set-Cookie 让 agent 的 cookie jar 累积
                    ("HTTP/1.1 200 OK", "ok".to_string(), redirect_cookie)
                } else {
                    ("HTTP/1.1 200 OK", "{}".to_string(), "")
                };
                let mut resp = format!(
                    "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                    body.len()
                );
                if !extra.is_empty() {
                    resp.push_str(&format!("Set-Cookie: {extra}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&body);
                stream.write_all(resp.as_bytes()).ok();
            }
        });
        (base, tx, handle)
    }

    #[test]
    fn doubao_client_full_login_flow() {
        // 模拟：用户已扫码 → 第一次 new → 第二次 confirmed
        let seq = vec![
            json!({"data": {"status": "new", "error_code": 0}}),
            json!({"data": {
                "status": "confirmed", "error_code": 0,
                "redirect_url": "/callback?code=abc"
            }}),
        ];
        let (base, tx, handle) = spawn_mock(seq, "sessionid=abc123; Path=/");
        let cfg = DoubaoClientConfig {
            base, aid: "497858".into(),
            user_agent: DOUBAO_UA.into(),
        };
        // 1) start：拿 csrf + QR URL
        let session = doubao_qr_start_with(cfg).expect("mock start 成功");
        assert_eq!(session.csrf, "csrf-mock");
        assert_eq!(session.token, "mocktoken");
        assert!(session.verification_uri.contains("scan-login"), "QR URL: {}", session.verification_uri);
        // 2) poll 第一次 → pending
        assert_eq!(doubao_qr_poll(&session).unwrap(), None);
        // 3) poll 第二次 → confirmed，返回 cookie
        let cookie = doubao_qr_poll(&session).unwrap().expect("确认后拿到 cookie");
        assert!(cookie.contains("sessionid=abc123"), "cookie: {cookie}");
        tx.send(()).ok(); handle.join().ok();
    }

    #[test]
    fn doubao_client_confirmed_no_redirect_with_cookie() {
        // 真机回归：扫码成功后 confirmed 但 redirect_url 为空，
        // sessionid 由 check 响应的 Set-Cookie 直接写入 jar。
        // 旧实现要求 redirect 非空 → 一直 Pending → 用户看到"扫码成功却无提示"。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let mut check_count = 0usize;
            loop {
                if rx.try_recv().is_ok() { break; }
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");

                let (body, cookie) = if path.contains("csrf_token") {
                    (json!({"data": {"passport_csrf_token": "csrf-mock"}}).to_string(), "")
                } else if path.contains("get_qrcode") {
                    let png = switch_qrterm::encode_png("https://www.doubao.com/scan-login?token=mocktoken").unwrap();
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
                    (json!({"data": {"token": "mocktoken", "qrcode": format!("data:image/png;base64,{b64}")}}).to_string(), "")
                } else if path.contains("check_qrconnect") {
                    check_count += 1;
                    if check_count == 1 {
                        (json!({"data": {"status": "scanned", "error_code": 0}}).to_string(), "")
                    } else {
                        // confirmed，无 redirect_url；sessionid 直接随本响应 Set-Cookie
                        (json!({"data": {"status": "confirmed", "error_code": 0}}).to_string(),
                         "sessionid=realseSSION; Path=/")
                    }
                } else {
                    ("{}".to_string(), "")
                };
                let mut resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                    body.len()
                );
                if !cookie.is_empty() {
                    resp.push_str(&format!("Set-Cookie: {cookie}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&body);
                stream.write_all(resp.as_bytes()).ok();
            }
        });
        let cfg = DoubaoClientConfig {
            base: format!("http://{addr}"), aid: "497858".into(), user_agent: DOUBAO_UA.into(),
        };
        let session = doubao_qr_start_with(cfg).unwrap();
        assert_eq!(doubao_qr_poll(&session).unwrap(), None, "scanned=pending");
        let cookie = doubao_qr_poll(&session).unwrap()
            .expect("confirmed 无 redirect 也必须成功返回 cookie");
        assert!(cookie.contains("sessionid=realseSSION"), "cookie: {cookie}");
        tx.send(()).ok(); handle.join().ok();
    }

    #[test]
    fn doubao_client_pending_then_expired() {
        let seq = vec![
            json!({"data": {"status": "scanned", "error_code": 0}}),
            json!({"data": {"status": "new", "error_code": 0, "description": "QRCode expired"}}),
        ];
        let (base, tx, handle) = spawn_mock(seq, "sessionid=x; Path=/");
        let cfg = DoubaoClientConfig { base, aid: "497858".into(), user_agent: DOUBAO_UA.into() };
        let session = doubao_qr_start_with(cfg).unwrap();
        assert_eq!(doubao_qr_poll(&session).unwrap(), None, "scanned=pending");
        assert_eq!(doubao_qr_poll(&session).unwrap(), None, "expired 也不返回 cookie（上层超时）");
        tx.send(()).ok(); handle.join().ok();
    }

    #[test]
    fn doubao_client_csrf_empty_rejected() {
        // 专项：csrf 为空必须报错（用返回空 csrf 的 mock）
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            loop {
                if rx.try_recv().is_ok() { break; }
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let mut buf = [0u8; 1024];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let body = if path.contains("csrf_token") {
                    json!({"data": {"passport_csrf_token": ""}}).to_string()
                } else { "{}".to_string() };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()
                );
                stream.write_all(resp.as_bytes()).ok();
            }
        });
        let cfg = DoubaoClientConfig { base: format!("http://{addr}"), aid: "1".into(), user_agent: "test".into() };
        let err = doubao_qr_start_with(cfg).unwrap_err();
        assert!(format!("{err}").contains("csrf"), "错误: {err}");
        tx.send(()).ok(); handle.join().ok();
    }

    /// 真机冒烟（需网络，默认忽略）：`cargo test -p switch-protocol -- --ignored`。
    /// 验证真实 passport API 可达 + QR PNG 解码出登录 URL。
    #[test]
    #[ignore = "需要访问真实 doubao.com passport API"]
    fn live_doubao_qr_start_smoke() {
        let session = doubao_qr_start().expect("真机 passport 应可达");
        assert!(!session.token.is_empty());
        assert!(!session.csrf.is_empty());
        assert!(
            session.verification_uri.contains("doubao.com") || session.verification_uri.contains("zjsms.com"),
            "QR URL: {}", session.verification_uri
        );
        println!("LIVE token={} ... uri={}", session.token, session.verification_uri);
    }
}
