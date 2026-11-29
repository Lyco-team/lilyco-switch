//! lilyco-switch CLI —— 统一多 AI 工具账号入口。
//! API-state / PKCE：终端 QR 直出（WorkBuddy / Qoder）。
//! CDP 网页 AI：委托 lilyco-webai（豆包/千问/Kimi/ZCode）。
//! Trae：本地设备流（需 Trae 客户端私钥）。

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use switch_core::{LoginKind, Realm, Tool};
use switch_qrterm::render;

#[derive(serde::Deserialize)]
struct Config {
    #[serde(default = "default_poll_ms")]
    poll_interval_ms: u64,
}

fn default_poll_ms() -> u64 { 2000 }

fn load_config() -> Config {
    let path = "config/providers.toml";
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or(Config { poll_interval_ms: 2000 })
}

fn main() {
    if let Err(e) = run() {
        eprintln!("❌ {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), switch_core::SwitchError> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");

    match cmd {
        "list" => list_accounts(),
        "help" | "-h" => { print_help(); Ok(()) }
        "lwebai" => delegate_lwebai(&args[2..]),
        tool_raw => login(tool_raw, args.get(2).map(String::as_str), &args[3..]),
    }
}

/// 终端 QR 登录（仅 API-state / PKCE 通道）。
/// CDP 工具：arg2 = 账号名（默认 default），rest = 透传给 lwebai 的 flags。
fn login(tool_raw: &str, arg2: Option<&str>, rest: &[String]) -> Result<(), switch_core::SwitchError> {
    let tool = Tool::parse(tool_raw).ok_or_else(|| {
        print_help();
        switch_core::SwitchError::Config(format!("未知工具 `{tool_raw}`"))
    })?;
    match tool.login_kind() {
        LoginKind::CdpCookie => {
            let account = arg2.unwrap_or("default");
            let mut lwebai_args: Vec<String> = vec![
                "login".into(), "--provider".into(), tool.as_str().into(),
                "--account".into(), account.into(),
            ];
            lwebai_args.extend(rest.iter().cloned());
            return delegate_lwebai(&lwebai_args);
        }
        LoginKind::LocalCallback => return Err(switch_core::SwitchError::Precondition(
            "Trae 登录需要本机已安装并登录 Trae 客户端（其 globalStorage/storage.json 内含 icube RSA 私钥信封，\
             授权 URL 的 device_id 必须与之同源）。本机未检测到该凭证；请在装有 Trae 的机器上\
             用 BuddySwitch GUI 登录 Trae，或提供 Trae 客户端安装后重试。".into()
        )),
        _ => {}
    }
    let realm = arg2.map(Realm::parse).unwrap_or(Realm::Cn);
    let cfg = load_config();
    println!("🔐 lilyco-switch · {} {} 终端扫码登录", tool.display(), realm.as_str());
    let session = switch_protocol::start(tool, realm)?;
    println!("\n📱 请用手机扫下面的二维码（终端直出）：\n");
    render(session.verification_uri(), io::stdout(), 2)?;
    println!("\n   授权链接: {}", session.verification_uri());
    println!("⏳ 等待扫码确认（最多 {}s）...\n", session.expires_in());
    let started = Instant::now();
    loop {
        if started.elapsed() >= Duration::from_secs(session.expires_in() as u64) {
            return Err(switch_core::SwitchError::Timeout(session.login_id().to_string()));
        }
        thread::sleep(Duration::from_millis(cfg.poll_interval_ms));
        match switch_protocol::poll(tool, realm, &session) {
            Ok(Some(meta)) => {
                println!("\n✅ 登录成功！{} {} | UID: {} | 昵称: {}",
                    meta.tool.display(), meta.realm.as_str(), meta.uid, meta.nickname);
                return Ok(());
            }
            Ok(None) => { print!("."); io::stdout().flush().ok(); }
            Err(e) => eprintln!("\n⚠️  轮询出错（继续重试）: {e}"),
        }
    }
}

/// 列出所有账号：BuddySwitch（WB/Trae/Qoder）+ lwebai（豆包/千问/Kimi/ZCode）。
fn list_accounts() -> Result<(), switch_core::SwitchError> {
    println!("📋 全部 AI 工具账号\n");
    // lwebai 账号
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let lwebai_store = PathBuf::from(&home).join(".local/share/lwebai/accounts");
    for tool in [Tool::Doubao, Tool::Qianwen, Tool::Kimi, Tool::Zcode] {
        let dir = lwebai_store.join(tool.as_str());
        let names: Vec<String> = std::fs::read_dir(&dir).ok()
            .into_iter().flatten().filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .filter_map(|e| e.path().file_stem().and_then(|s| s.to_str()).map(str::to_string))
            .collect();
        if names.is_empty() {
            println!("  {:<12} {} —（未登录，用 `lilyco-switch {} <账号名>`，如 `lilyco-switch {} work`）", tool.display(), tool.as_str(), tool.as_str(), tool.as_str());
        } else {
            println!("  {:<12} {} ✅ {}", tool.display(), tool.as_str(), names.join(", "));
        }
    }
    // BuddySwitch 账号（CN/Global）
    for realm in [Realm::Cn, Realm::Global] {
        let file = if realm == Realm::Cn { "accounts.json" } else { "accounts.global.json" };
        let p = PathBuf::from(&home).join(".buddy-switch").join(file);
        match std::fs::read_to_string(&p) {
            Ok(s) => {
                let names: Vec<String> = serde_json::from_str::<serde_json::Value>(&s).ok()
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default().iter()
                    .filter_map(|a| a.get("nickname").and_then(|n| n.as_str()).map(str::to_string))
                    .collect();
                println!("  WorkBuddy   {:<6} {} {}", realm.as_str(), "✅", names.join(", "));
            }
            Err(_) => println!("  WorkBuddy   {:<6} —", realm.as_str()),
        }
    }
    println!("\n💡 CDP 工具可 `lilyco-switch lwebai accounts` 看详情");
    Ok(())
}

/// 委托给 lwebai（CDP 网页 AI）。
fn delegate_lwebai<S: AsRef<str>>(args: &[S]) -> Result<(), switch_core::SwitchError> {
    let exe = find_lwebai().ok_or_else(|| switch_core::SwitchError::Precondition(
        "找不到 lwebai，请先安装 lilyco-ai（~/.local/bin/lwebai）".into()
    ))?;
    let status = Command::new(&exe).args(args.iter().map(|s| s.as_ref())).status()
        .map_err(|e| switch_core::SwitchError::Network(format!("启动 lwebai 失败: {e}")))?;
    if !status.success() {
        return Err(switch_core::SwitchError::Network(format!("lwebai 退出码: {status}")));
    }
    Ok(())
}

fn find_lwebai() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    let p = PathBuf::from(home).join(".local/bin/lwebai");
    if p.exists() { Some(p) } else { None }
}

fn print_help() {
    println!("用法: lilyco-switch <tool> [cn|global] | list | lwebai <args>\n");
    println!("统一入口支持:");
    for t in Tool::ALL {
        println!("  {:<12} {:<10} {}", t.as_str(), t.display(), kind_hint(t));
    }
    println!("\n  list                 列出所有工具的已登录账号");
    println!("  lwebai <args>        直接透传 lwebai 命令");
    println!("\n说明：");
    println!("  WorkBuddy/Qoder  第二参数是 realm：cn | global");
    println!("  豆包/千问/Kimi/ZCode  第二参数是账号名（默认 default），后续 flag 透传 lwebai");
    println!("  例：lilyco-switch doubao work --fresh（登录豆包第二个账号）");
    println!("\n例: lilyco-switch workbuddy cn | lilyco-switch qoder global | lilyco-switch list");
}

fn kind_hint(t: Tool) -> &'static str {
    match t.login_kind() {
        LoginKind::ApiState => "API-state 终端 QR ✅",
        LoginKind::DevicePkce => "PKCE 设备流终端 QR ✅",
        LoginKind::LocalCallback => "Trae 客户端本地设备流",
        LoginKind::CdpCookie => "CDP 网页扫码（lwebai）✅",
    }
}
