"""Loopback-only conditional-object witness, modeled on s3_emulator.rs."""

import hashlib
import hmac
import http.server
import ssl
import subprocess
import threading
import urllib.parse
from xml.sax.saxutils import escape


def signed(request, body):
    """Verify the pilot's canonical SigV4 request with the fixture credentials."""
    date = request.headers.get("x-amz-date", "")
    payload = hashlib.sha256(body).hexdigest()
    if not date or request.headers.get("x-amz-content-sha256") != payload:
        return False
    names = ["host", "x-amz-content-sha256", "x-amz-date"]
    if request.command == "PUT":
        names.insert(1, "if-none-match")
    headers = "".join(f"{name}:{request.headers.get(name, '')}\n" for name in names)
    fields = ";".join(names)
    url = urllib.parse.urlsplit(request.path)
    canonical = "\n".join([request.command, url.path, url.query, headers, fields, payload])
    parts = [date[:8], "us-east-1", "s3", "aws4_request"]
    scope = "/".join(parts)
    digest = hashlib.sha256(canonical.encode()).hexdigest()
    message = f"AWS4-HMAC-SHA256\n{date}\n{scope}\n{digest}"
    key = b"AWS4wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
    for part in parts:
        key = hmac.digest(key, part.encode(), "sha256")
    signature = hmac.digest(key, message.encode(), "sha256").hex()
    expected = (f"AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/{scope}, "
                f"SignedHeaders={fields}, Signature={signature}")
    return hmac.compare_digest(request.headers.get("Authorization", ""), expected)


class Witness:
    def __init__(self, directory):
        self.objects = {}
        self.overwrites = False
        self.interrupt_put = None
        self.lock = threading.Lock()
        cert, key, der = [directory / name for name in ("cert.pem", "key.pem", "cert.der")]
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                        "-days", "1", "-subj", "/CN=localhost", "-addext",
                        "basicConstraints=critical,CA:FALSE", "-addext",
                        "subjectAltName=IP:127.0.0.1", "-keyout", str(key),
                        "-out", str(cert)], check=True, capture_output=True)
        subprocess.run(["openssl", "x509", "-in", str(cert), "-outform", "DER",
                        "-out", str(der)], check=True, capture_output=True)
        for path in (cert, key, der):
            path.chmod(0o600)
        fixture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def respond(self, status, body=b"", version=None):
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                if version is not None:
                    self.send_header("ETag", f'"v{version}"')
                self.end_headers()
                self.wfile.write(body)

            def dispatch(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                if not signed(self, body):
                    return self.respond(403)
                url = urllib.parse.urlsplit(self.path)
                with fixture.lock:
                    if self.command == "PUT":
                        if self.headers.get("If-None-Match") != "*":
                            return self.respond(400)
                        if url.path in fixture.objects and not fixture.overwrites:
                            return self.respond(412)
                        version = len(fixture.objects) + 1
                        fixture.objects[url.path] = (body, version)
                        if fixture.interrupt_put:
                            received, release = fixture.interrupt_put
                            fixture.interrupt_put = None
                            received.set()
                            release.wait(5)
                            return self.respond(503)
                        return self.respond(200, version=version)
                    if url.path == "/witness":
                        params = urllib.parse.parse_qs(url.query)
                        prefix = "/witness/" + params.get("prefix", [""])[0]
                        keys = sorted(key[9:] for key in fixture.objects if key.startswith(prefix))
                        limit = int(params.get("max-keys", ["1000"])[0])
                        xml = ("<ListBucketResult><IsTruncated>" +
                               str(len(keys) > limit).lower() + "</IsTruncated>" +
                               f"<KeyCount>{len(keys[:limit])}</KeyCount>" +
                               "".join(f"<Contents><Key>{escape(key)}</Key></Contents>"
                                       for key in keys[:limit]) + "</ListBucketResult>")
                        return self.respond(200, xml.encode())
                    found = fixture.objects.get(url.path)
                    if found is None:
                        return self.respond(404)
                    return self.respond(200, found[0], found[1])

            do_GET = dispatch
            do_PUT = dispatch

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        self.endpoint = f"https://127.0.0.1:{self.server.server_port}"
        self.der = der
        self.thread = threading.Thread(target=self.server.serve_forever)
        self.thread.start()

    def close(self):
        self.server.shutdown()
        self.thread.join()
        self.server.server_close()
