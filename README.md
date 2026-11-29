# lilyco-switch

统一多 AI 工具账号入口：终端二维码登录 + 账号切换（Rust，按 lyco_dev 规范）。

覆盖 **WorkBuddy / Trae / Qoder / 豆包 / 千问 / Kimi / ZCode** 共 7 个工具，
三条登录通道（API-state / PKCE 设备流 / CDP 网页扫码）均已真机验证。
详见 [docs/architecture.md](docs/architecture.md)。

## 快速开始

```bash
cargo test --workspace
cargo run -p switch-cli -- help
cargo run -p switch-cli -- list                      # 汇总所有工具账号
cargo run -p switch-cli -- workbuddy cn              # CN 版终端 QR
cargo run -p switch-cli -- qoder global              # Qoder 国际版 PKCE 终端 QR
cargo run -p switch-cli -- doubao work --fresh       # CDP 登录豆包第二账号
cargo run -p switch-cli -- doubao-client work         # 豆包客户端 QR 登录（passport API）
cargo run -p switch-cli -- models                     # 列所有工具模型
cargo run -p switch-cli -- gateway start              # 启动豆包多模型网关（OpenAI 兼容）
```

## 通道说明

- **WorkBuddy / Qoder**：`qrcode` crate 编码授权 URL + 纯 ASCII `██`/空格终端输出，
  SSH/无桌面可扫（已用 zbarimg 反扫验证 URL 完全一致）。
- **豆包 / 千问 / Kimi / ZCode**：委托本机 `lwebai`（lilyco-webai，CDP 驱动网页扫码，cookie 0600 落盘），
  第二参数是账号名，后续 flag 透传 lwebai。
- **豆包客户端**（`doubao-client`）：抖音 passport QR 登录（非网页 CDP），cookie 0600 落盘；
  配合 `gateway` 子命令启动 doubao2api 多模型网关（BuddySwitch external-gateway 模式），
  支持豆包/DeepSeek/Kimi/GLM 等模型，OpenAI 兼容 `/v1/*`。
- **Trae**：需本机 Trae 客户端 icube 设备私钥，给出明确前置错误提示（不静默失败）。
