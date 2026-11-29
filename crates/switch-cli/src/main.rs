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

/// 保存客户端 cookie 文件（unix 上 0600，其他平台仅写文件）。
fn save_client_cookie(dir: &std::path::Path, account: &str, cookie: &str) -> Result<PathBuf, switch_core::SwitchError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| switch_core::SwitchError::Config(format!("创建账号目录: {e}")))?;
    let path = dir.join(format!("{account}.json"));
    let body = serde_json::json!({
        "provider": "doubao", "account": account,
        "cookie": cookie, "saved_at": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
    });
    std::fs::write(&path, serde_json::to_string_pretty(&body).unwrap())
        .map_err(|e| switch_core::SwitchError::Config(format!("写账号: {e}")))?;
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| switch_core::SwitchError::Config(format!("设权限: {e}")))?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn client_cookie_saved_with_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lilyco-switch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = save_client_cookie(&dir, "unit", "sessionid=abc; ttwid=xyz").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "cookie 文件必须 0600，实际 {:o}", mode);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["provider"], "doubao");
        assert_eq!(v["account"], "unit");
        assert_eq!(v["cookie"], "sessionid=abc; ttwid=xyz");
        std::fs::remove_dir_all(&dir).ok();
    }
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
        "doubao-client" => doubao_client_login(args.get(2).map(String::as_str)),
        "models" => list_models(args.get(2).map(String::as_str)),
        "gateway" => gateway_command(args.get(2).map(String::as_str), &args[3..]),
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

/// 豆包客户端 QR 登录（passport API，非网页 CDP）。
/// 二维码 URL → 终端渲染 → 轮询 cookies → 0600 落盘，供 doubao2api 网关使用。
fn doubao_client_login(account: Option<&str>) -> Result<(), switch_core::SwitchError> {
    let account = account.unwrap_or("default");
    println!("🔐 豆包客户端 QR 登录（passport API，客户端通道）\n");
    let session = switch_protocol::doubao_qr_start()?;
    println!("📱 请用豆包 App 扫下面的二维码：\n");
    render(&session.verification_uri, io::stdout(), 2)?;
    println!("\n   授权链接: {}", session.verification_uri);
    println!("⏳ 等待扫码确认（最多 180s）...\n");
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(180) {
        thread::sleep(Duration::from_millis(1500));
        match switch_protocol::doubao_qr_poll(&session) {
            Ok(Some(cookie)) => {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                let dir = PathBuf::from(&home).join(".local/share/lilyco-switch/doubao-client");
                let path = save_client_cookie(&dir, account, &cookie)?;
                println!("\n✅ 登录成功！cookie 已保存（0600）: {}", path.display());
                println!("   用 `lilyco-switch gateway start` 启动多模型网关");
                return Ok(());
            }
            Ok(None) => { print!("."); io::stdout().flush().ok(); }
            Err(e) => eprintln!("\n⚠️  轮询出错（继续重试）: {e}"),
        }
    }
    Err(switch_core::SwitchError::Timeout(session.login_id))
}

/// 列出所有工具支持的模型（BuddySwitch 外部网关模型清单风格）。
fn list_models(filter: Option<&str>) -> Result<(), switch_core::SwitchError> {
    println!("📦 各工具支持的模型\n");
    let groups: &[(&str, &[&str])] = &[
        ("豆包客户端 (external-gateway)", &[
            "auto", "doubao-2.1-lite", "doubao-2.1-pro", "deepseek-v4-flash",
            "kimi-k3.1-pro", "kimi-k3.1-pro-fast", "kimi-k3", "glm-5.3", "glm-5.3-flash",
            "deepseek-v4-pro", "doubao", "doubao-think", "doubao-expert",
            "doubao-image", "doubao-music", "doubao-video",
        ]),
        ("ChatGPT (lchatgpt)", &["gpt-6.2-sol", "gpt-6", "chat (网页默认模型)"]),
        ("DeepSeek (ldeepseek)", &["deepseek-chat", "deepseek-reasoner"]),
        ("WorkBuddy (CN/Global)", &["按账号订阅的 ModelScope/Ark 模型目录"]),
        ("Qoder (CN/Global)", &["按账号订阅的模型目录"]),
    ];
    for (name, models) in groups {
        if let Some(f) = filter {
            if !name.to_ascii_lowercase().contains(&f.to_ascii_lowercase()) { continue; }
        }
        println!("  {name}:");
        println!("    {}\n", models.join(" · "));
    }
    println!("💡 豆包多模型需启动网关: lilyco-switch gateway start");
    Ok(())
}

/// 多模型网关：启动/停止 doubao2api（BuddySwitch external-gateway 同款）。
fn gateway_command(action: Option<&str>, rest: &[String]) -> Result<(), switch_core::SwitchError> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let d2a = PathBuf::from(&home).join(".local/share/lilyco-doubao/doubao2api-main");
    match action.unwrap_or("status") {
        "start" => {
            if !d2a.exists() { return Err(switch_core::SwitchError::Precondition(
                "未找到 doubao2api（~/.local/share/lilyco-doubao/doubao2api-main）".into())); }
            // 检查是否已有 cookie 落盘
            let store = PathBuf::from(&home).join(".local/share/lilyco-switch/doubao-client");
            let has_cookie = std::fs::read_dir(&store).ok().into_iter().flatten()
                .any(|e| e.ok().map(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json")).unwrap_or(false));
            println!("🚀 启动豆包多模型网关（doubao2api，OpenAI 兼容）");
            println!("   端口 9090 · /v1/models · /v1/chat/completions");
            if !has_cookie { println!("   ⚠️  尚无客户端 cookie，先跑 `lilyco-switch doubao-client`"); }
            let status = Command::new(d2a.join(".venv/bin/python"))
                .arg("-m").arg("doubao2api").args(rest)
                .current_dir(&d2a).status()
                .map_err(|e| switch_core::SwitchError::Network(format!("启动网关失败: {e}")))?;
            if !status.success() { return Err(switch_core::SwitchError::Network(format!("网关退出: {status}"))); }
            Ok(())
        }
        "status" => {
            match ureq::get("http://127.0.0.1:9090/health").call() {
                Ok(r) => {
                    let v: serde_json::Value = r.into_body().read_json().unwrap_or_default();
                    println!("✅ 网关在线: {}", serde_json::to_string_pretty(&v).unwrap_or_default());
                }
                Err(_) => println!("⏸️  网关未运行（`lilyco-switch gateway start` 启动）"),
            }
            Ok(())
        }
        "models" => {
            match ureq::get("http://127.0.0.1:9090/v1/models").call() {
                Ok(r) => {
                    let v: serde_json::Value = r.into_body().read_json().unwrap_or_default();
                    for m in v.get("data").and_then(|d| d.as_array()).into_iter().flatten() {
                        println!("  {}", m.get("id").and_then(|s| s.as_str()).unwrap_or("?"));
                    }
                    Ok(())
                }
                Err(_) => Err(switch_core::SwitchError::Precondition("网关未运行".into())),
            }
        }
        other => Err(switch_core::SwitchError::Config(format!("未知 gateway 操作: {other}（start/status/models）"))),
    }
}

fn print_help() {
    println!("用法: lilyco-switch <tool> [cn|global] | list | lwebai <args>\n");
    println!("统一入口支持:");
    for t in Tool::ALL {
        println!("  {:<12} {:<10} {}", t.as_str(), t.display(), kind_hint(t));
    }
    println!("\n  list                 列出所有工具的已登录账号");
    println!("  models [filter]      列出各工具支持的模型（豆包客户端含 deepseek/kimi/glm）");
    println!("  doubao-client [账号] 豆包客户端 QR 登录（passport API，非网页 CDP）");
    println!("  gateway start|status|models  豆包多模型网关（OpenAI 兼容，BuddySwitch 模式）");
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
