"""Local dev server for Sky Editor.

    python scripts/dev.py [--port 8080] [--assets <game dir or data/assets>]

Serves web/. With --assets, also exposes that directory read-only at
/__assets/ (plus /__assets/__list.json) so the editor can be opened with
?dev=1 for automated testing without the directory picker. Development only:
the shipped editor never fetches game files over HTTP.
"""
import argparse, json, os, posixpath, urllib.parse
from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "web")
ASSETS = None
LISTING = None

def build_listing(base):
    out = []
    for d, dirs, files in os.walk(base):
        dirs[:] = [x for x in dirs if x.lower() not in ("audioextra", "audio", "fonts", "videos")]
        for f in files:
            p = os.path.join(d, f)
            out.append((os.path.relpath(p, base).replace("\\", "/"), os.path.getsize(p)))
    return json.dumps(out).encode()

class H(SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=ROOT, **k)
    def end_headers(self):
        self.send_header("Cache-Control", "no-store")
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        super().end_headers()
    def do_GET(self):
        global LISTING
        path = urllib.parse.unquote(urllib.parse.urlparse(self.path).path)
        if path.startswith("/__assets/"):
            if not ASSETS:
                return self.send_error(404, "no --assets given")
            rel = path[len("/__assets/"):]
            if rel == "__list.json":
                if LISTING is None:
                    LISTING = build_listing(ASSETS)
                body = LISTING
                self.send_response(200); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
            rel = posixpath.normpath(rel)
            if rel.startswith("..") or os.path.isabs(rel):
                return self.send_error(403)
            full = os.path.join(ASSETS, *rel.split("/"))
            if not os.path.isfile(full):
                return self.send_error(404)
            with open(full, "rb") as f:
                body = f.read()
            self.send_response(200); self.send_header("Content-Type", "application/octet-stream"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
        return super().do_GET()
    def log_message(self, fmt, *args):
        pass

SimpleHTTPRequestHandler.extensions_map[".wasm"] = "application/wasm"
SimpleHTTPRequestHandler.extensions_map[".js"] = "text/javascript"

if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8137)
    ap.add_argument("--assets")
    a = ap.parse_args()
    ASSETS = os.path.abspath(a.assets) if a.assets else None
    print(f"Sky Editor dev server: http://localhost:{a.port}/" + (f"  (dev assets: {ASSETS}, open ?dev=1)" if ASSETS else ""))
    ThreadingHTTPServer(("127.0.0.1", a.port), H).serve_forever()
