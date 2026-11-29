//! lilyco-switch CLI —— 终端二维码登录 POC。
//! 流程：start(state/uri) → 终端渲染 QR → 轮询 token → 输出账号摘要。

use serde::Deserialize;
use std::io::{self, Write};
use std::thread;
use std::time::{Duration, Instant};
use switch_core::{Realm, Tool};
use switch_qrterm::render;

#[derive(Debug, Deserialize)]
struct ProvidersConfig {
    #[serde(default = "default_poll_ms")]
    poll_interval_ms: u64,
    #[serde(default = "default_max_wait")]
    max_wait_secs: u64,
}

fn default_poll_ms() -> u64 { 2000 }
fn default_max_wait() -> u64 { 600 }

fn main() {
    if let Err(e) = run() {
        eprintln!("❌ {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), switch_core::SwitchError> {
    let args: Vec<String> = std::env::args().collect();
    let tool = parse_tool(args.get(1).map(String::as_str));
    let realm = parse_realm(args.get(2).map(String::as_str));
    let cfg = load_config();

    println!("🔐 lilyco-switch · {} {} 终端扫码登录", tool_label(tool), realm.as_str());
    println!("   正在向官方申请授权 state ...\n");

    let session = switch_protocol::start(tool, realm)?;
    println!("📱 请用手机扫下面的二维码（终端直出，无需浏览器）：\n");
    render(&session.verification_uri, io::stdout(), 2)?;
    println!("\n   授权链接: {}", session.verification_uri);
    println!("   （扫码后打开的是 WorkBuddy 授权页，不是 QQ/微信登录页 —— 两者二维码不同）\n");
    println!("⏳ 等待扫码确认（每 {}s 轮询一次，最多 {}s）...",
        cfg.poll_interval_ms / 1000, cfg.max_wait_secs);

    let started = Instant::now();
    loop {
        if started.elapsed() >= Duration::from_secs(cfg.max_wait_secs) {
            return Err(switch_core::SwitchError::Timeout(session.login_id.clone()));
        }
        thread::sleep(Duration::from_millis(cfg.poll_interval_ms));
        match switch_protocol::poll_once(tool, realm, &session.auth_state.0) {
            Ok(Some(meta)) => {
                println!("\n✅ 登录成功！");
                println!("   昵称: {} | UID: {} | realm: {} | domain: {}",
                    meta.nickname, meta.uid, meta.realm.as_str(), meta.domain);
                return Ok(());
            }
            Ok(None) => {
                print!(".");
                io::stdout().flush().ok();
            }
            Err(e) => {
                eprintln!("\n⚠️  轮询出错（继续重试）: {e}");
            }
        }
    }
}

fn load_config() -> ProvidersConfig {
    let path = "config/providers.toml";
    let default = ProvidersConfig { poll_interval_ms: 2000, max_wait_secs: 600 };
    match std::fs::read_to_string(path) {
        Ok(s) => toml::from_str(&s).unwrap_or(default),
        Err(_) => default,
    }
}

fn parse_tool(s: Option<&str>) -> Tool {
    match s.unwrap_or("workbuddy").to_ascii_lowercase().as_str() {
        "trae" => Tool::Trae,
        "qoder" => Tool::Qoder,
        _ => Tool::WorkBuddy,
    }
}

fn parse_realm(s: Option<&str>) -> Realm {
    match s.unwrap_or("cn").to_ascii_lowercase().as_str() {
        "global" | "ai" | "workbuddy-ai" => Realm::Global,
        _ => Realm::Cn,
    }
}

fn tool_label(t: Tool) -> &'static str {
    match t {
        Tool::WorkBuddy => "WorkBuddy",
        Tool::Trae => "Trae",
        Tool::Qoder => "Qoder",
    }
}
