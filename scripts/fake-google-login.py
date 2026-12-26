#!/usr/bin/env python3
"""The two places where a program gets a token at Google, for a test.

    python3 scripts/fake-google-login.py <port> <public key of the account>

It checks what the real ones check: the header, and the signature of the account.
"""
import base64
import http.server
import json
import subprocess
import sys
import tempfile
import time
import urllib.parse


def decoded(text):
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def is_signed(assertion):
    text, _, signature = assertion.rpartition(".")
    claims = json.loads(decoded(text.split(".")[1]))
    with tempfile.NamedTemporaryFile() as file:
        file.write(decoded(signature))
        file.flush()
        check = ["openssl", "dgst", "-sha256", "-verify", sys.argv[2], "-signature", file.name]
        signed = subprocess.run(check, input=text.encode(), capture_output=True).returncode == 0
    return (signed and claims["iss"] == "shop@test" and claims["aud"].endswith("/token")
            and claims["exp"] > time.time() and "cloud-platform" in claims["scope"])


class Login(http.server.BaseHTTPRequestHandler):
    def answer(self, status):
        body = json.dumps({"access_token": "test", "expires_in": 3600, "token_type": "Bearer"} if status == 200 else {})
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        is_token = self.path == "/computeMetadata/v1/instance/service-accounts/default/token"
        allowed = not is_token or self.headers.get("Metadata-Flavor") == "Google"
        self.answer(200 if allowed else 403)

    def do_POST(self):
        body = self.rfile.read(int(self.headers["content-length"])).decode()
        form = dict(urllib.parse.parse_qsl(body))
        allowed = form.get("grant_type") == "urn:ietf:params:oauth:grant-type:jwt-bearer" and is_signed(form["assertion"])
        self.answer(200 if allowed else 401)

    def log_message(self, *_):
        pass


http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), Login).serve_forever()
