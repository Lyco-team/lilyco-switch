"""Run against a locally built gateway binary; all upstreams are local mocks."""
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, build_opener, ProxyHandler

key = secrets.token_hex(24)
calls = []
mode = {"a": "deny", "b": "ok"}
opener = build_opener(ProxyHandler({}))


class Mock(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, data, content_type="application/json"):
        payload = data if isinstance(data, bytes) else json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        self.reply(200, {"data": [{"id": m} for m in ("alpha-free", "beta-free", "paid")]})

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        provider, model = self.server.provider, req["model"]
        calls.append((provider, model))
        if model == "paid":
            self.reply(500, {"error": {"message": "unexpected paid route"}})
        elif mode[provider] == "deny":
            self.reply(403, {"error": {"message": "permission denied"}})
        elif mode[provider] == "account":
            self.reply(429, {"error": {"message": "account quota exhausted"}})
        elif provider == "a" and model == "alpha-free" and mode[provider] == "model":
            self.reply(429, {"error": {"code": "model_rate_limit_exceeded", "scope": "model"}})
        elif req.get("stream"):
            self.reply(200, b'data: {"choices":[{"delta":{"content":"PONG"}}]}\n\ndata: [DONE]\n\n', "text/event-stream")
        else:
            self.reply(200, {"model": model, "choices": [{"message": {"role": "assistant", "content": "PONG"}}]})


def main():
    binary = Path(sys.argv[1]).resolve()
    servers = []
    for provider in ("a", "b"):
        s = ThreadingHTTPServer(("127.0.0.1", 0), Mock)
        s.provider = provider
        servers.append(s)
        threading.Thread(target=s.serve_forever, daemon=True).start()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    cfg = f"""[server]
bind="127.0.0.1"
port={port}
[server.access]
api_key_env="SMOKE_KEY"
[routing]
order=["a","b"]
cooldown_secs=60
max_attempts=6
request_timeout_secs=5
"""
    for provider, s in zip(("a", "b"), servers):
        cfg += f"""
[providers.{provider}]
kind="openai"
[providers.{provider}.endpoint]
base_url="http://127.0.0.1:{s.server_port}/v1"
label="{provider}"
[providers.{provider}.models]
default="paid"
fallback=["paid","alpha-free","beta-free"]
free_models=["alpha-free","beta-free"]
"""
    def call(path, data=None, auth=True):
        headers = {"Content-Type": "application/json"}
        if auth:
            headers["Authorization"] = "Bearer " + key
        req = Request(f"http://127.0.0.1:{port}" + path,
                      data=None if data is None else json.dumps(data).encode(),
                      headers=headers)
        try:
            with opener.open(req, timeout=8) as response:
                return response.status, response.read().decode()
        except HTTPError as e:
            return e.code, e.read().decode()

    def chat(model, stream=False, auth=True):
        return call("/v1/chat/completions", {"model": model, "stream": stream,
                    "messages": [{"role": "user", "content": "ping"}]}, auth)

    def check(label, condition):
        assert condition, (label, calls)
        print("PASS", label, flush=True)
        calls.clear()

    with tempfile.TemporaryDirectory(prefix="gateway-test-") as tmp:
        path = Path(tmp) / "fixture.toml"
        path.write_text(cfg)
        env = dict(os.environ, SMOKE_KEY=key, NO_PROXY="127.0.0.1,localhost",
                   no_proxy="127.0.0.1,localhost")
        proc = subprocess.Popen([str(binary), str(path)], env=env,
                                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        try:
            for _ in range(60):
                try:
                    if call("/healthz", auth=False)[0] == 200:
                        break
                except OSError:
                    time.sleep(.1)
            else:
                raise RuntimeError("gateway did not start")
            check("missing gateway credential", chat("a/alpha-free", auth=False)[0] == 401 and not calls)
            check("model list requires authentication", call("/v1/models", auth=False)[0] == 401 and call("/v1/models")[0] == 200)
            check("upstream permission denial is terminal", chat("a/alpha-free")[0] == 403 and calls == [("a", "alpha-free")])
            mode["a"] = "model"
            status, body = chat("a/alpha-free")
            check("model-specific limit -> configured alternative", status == 200 and "PONG" in body and calls == [("a", "alpha-free"), ("b", "alpha-free")])
            status, body = chat("a/beta-free", True)
            check("other model unaffected; SSE", status == 200 and "[DONE]" in body and "PONG" in body and calls == [("a", "beta-free")])
            mode["a"] = "account"
            status, body = chat("a/beta-free")
            check("provider cooldown", status == 200 and calls == [("a", "beta-free"), ("b", "beta-free")])
            mode["b"] = "account"
            status, body = chat("a/alpha-free")
            check("no paid fallback", status == 429 and calls and all(p == "b" and m != "paid" for p, m in calls))
            check("all providers cooling: no extra calls", chat("a/alpha-free")[0] != 200 and not calls)
            print("8/8 HTTP checks passed")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            for s in servers:
                s.shutdown()
                s.server_close()


if __name__ == "__main__":
    main()
