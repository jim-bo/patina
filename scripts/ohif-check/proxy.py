# Serve the OHIF build and proxy /dicomweb/* to the project's DICOMweb root,
# adding the sign-in token, so OHIF talks to Patina from the same origin.
import http.server, json, os, sys, urllib.request
DIST = sys.argv[1]
sess = json.load(open(os.path.join(os.path.dirname(__file__), "session.json")))
ROOT = os.environ.get("ROOT") or f"http://127.0.0.1:7390/api/v1/projects/{sess['project']}/dicomweb"
LOG = open(os.path.join(os.path.dirname(__file__), "requests.log"), "a")
class H(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=DIST, **k)
    def log_message(self, *a):
        pass
    def do_GET(self):
        if self.path.startswith("/dicomweb/"):
            return self.proxy()
        path = self.path.split("?")[0]
        if not os.path.exists(os.path.join(DIST, path.lstrip("/"))) or path == "/":
            self.path = "/index.html"
        return super().do_GET()
    def proxy(self):
        url = ROOT + self.path[len("/dicomweb"):]
        h = {"authorization": "Bearer " + sess["token"]}
        if self.headers.get("accept"):
            h["accept"] = self.headers["accept"]
        r = urllib.request.Request(url, headers=h)
        try:
            resp = urllib.request.urlopen(r)
            status, body, ct = resp.status, resp.read(), resp.headers.get("content-type")
        except urllib.error.HTTPError as e:
            status, body, ct = e.code, e.read(), e.headers.get("content-type")
        LOG.write(f"{status} {self.headers.get('accept')} {self.path}\n"); LOG.flush()
        self.send_response(status)
        if ct:
            self.send_header("content-type", ct)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
http.server.ThreadingHTTPServer(("127.0.0.1", 8099), H).serve_forever()
