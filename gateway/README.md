# lilyco-switch gateway

Independent loopback-only OpenAI-compatible aggregation service. It does not
modify existing CLI login flows, import browser/client sessions, or implement
private provider protocols. Configure independently authorized API endpoints with
API keys supplied via environment variables. Never put secrets into TOML or Git.

Copy config.example.toml to config.local.toml, set your authorized endpoints,
model IDs, and environment variables listed in the configuration. Example
endpoints are placeholders.

```sh
cd gateway
cargo test --workspace --locked
cargo run -p hub-server --release -- config.local.toml
```

OpenCode Base URL: http://127.0.0.1:57910/v1, with the key from SWITCH_GATEWAY_KEY.
Model IDs use provider/model. Endpoints: GET /healthz, authenticated
GET /v1/models and POST /v1/chat/completions. Streaming responses are passed
through without rewriting content. An error after streaming begins is not retried.

HTTP 400/401/402/403 are terminal. Account-wide 429s cool the provider;
a structured model-scoped 429 cools only its model. Free requests only use
operator-verified free_models. Use independently authorized services and respect
provider limits; do not duplicate accounts across provider IDs to avoid limits.

The module is independent of the existing lilyco-switch gateway start command.
No production service is installed or replaced.

## Local integration test

Build the gateway and run the loopback-only HTTP fixture:

~~~sh
cargo build -p hub-server
python3 tests/smoke.py target/debug/lilyco-switch-gateway
~~~

No real provider credentials or quota are used by this test.

## Binary releases

Gateway tags use `gateway-vX.Y.Z`, independently of the CLI's `vX.Y.Z`
tags. Gateway prereleases provide platform-specific archives and SHA256SUMS.
Verify the archive checksum, extract it, then invoke the binary with the path to
a locally configured TOML file. CI runs the gateway unit tests, local HTTP
fixture, and existing CLI regression without external provider credentials.
