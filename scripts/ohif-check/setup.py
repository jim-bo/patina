# Sign in, make a project, STOW a folder of DICOM files in batches, or pull
# a study from the Imaging Data Commons when the argument is idc:<StudyUID>.
import json, sys, os, glob, time, urllib.request, uuid
# Run by run.sh against its server on port 7390.
S = "http://127.0.0.1:7390"
def req(method, path, body=None, headers={}):
    r = urllib.request.Request(S + path, data=body, method=method, headers=headers)
    try:
        with urllib.request.urlopen(r) as resp:
            return resp.status, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()
st, b = req("POST", "/api/v1/auth/login", json.dumps({"login": "alice", "password": "a good password", "client": "ohif-check"}).encode(), {"content-type": "application/json"})
tok = json.loads(b)["token"]
H = {"authorization": "Bearer " + tok}
st, b = req("POST", "/api/v1/projects", json.dumps({"name": "OHIF check"}).encode(), {**H, "content-type": "application/json"})
p = json.loads(b)
pid = p.get("id") or p.get("info", {}).get("id")
for folder in sys.argv[1:]:
    if folder.startswith("idc:"):
        st, b = req("POST", f"/api/v1/projects/{pid}/dicomweb/idc", json.dumps({"studies": [folder[4:]]}).encode(), {**H, "content-type": "application/json"})
        job = json.loads(b)
        assert st == 200, b
        print("IDC:", job["label"])
        while job["state"] in ("queued", "running"):
            time.sleep(2)
            job = json.loads(req("GET", f"/api/v1/jobs/{job['id']}", None, H)[1])
        print("IDC:", job["state"], job.get("result", {}).get("stored"), "stored,", len(job.get("result", {}).get("failed", [])), "failed", job.get("error") or "")
        continue
    files = sorted(glob.glob(folder + "/*.dcm"))
    for i in range(0, len(files), 40):
        bnd = uuid.uuid4().hex
        body = b""
        for f in files[i:i+40]:
            body += b"--" + bnd.encode() + b"\r\nContent-Type: application/dicom\r\n\r\n" + open(f, "rb").read() + b"\r\n"
        body += b"--" + bnd.encode() + b"--\r\n"
        st, b = req("POST", f"/api/v1/projects/{pid}/dicomweb/studies", body, {**H, "content-type": f'multipart/related; type="application/dicom"; boundary={bnd}'})
        print(folder, i, st)
json.dump({"token": tok, "project": pid}, open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "session.json"), "w"))
st, b = req("GET", f"/api/v1/projects/{pid}/dicomweb/studies", None, H)
for s in json.loads(b):
    print(s["0020000D"]["Value"][0], s.get("00080061", {}).get("Value"), s["00201208"]["Value"][0])
