"""Exercise Patina's DICOMweb with dicomweb-client, the library 3D Slicer's
DICOMweb browser uses: search, metadata, whole series, frames, bulk data,
rendered, and upload. Run after setup.py; prints one line per check."""
import json, os, sys
from dicomweb_client.api import DICOMwebClient

sess = json.load(open(os.path.join(os.path.dirname(__file__), "session.json")))
url = os.environ.get("ROOT") or f"http://127.0.0.1:7390/api/v1/projects/{sess['project']}/dicomweb"
headers = {} if os.environ.get("ROOT") else {"Authorization": "Bearer " + sess["token"]}
c = DICOMwebClient(url=url, headers=headers)

studies = c.search_for_studies()
print("studies", len(studies))
st = studies[0]["0020000D"]["Value"][0]
series = c.search_for_series(st)
print("series", len(series))
se = series[0]["0020000E"]["Value"][0]
found = c.search_for_studies(search_filters={"PatientID": studies[0]["00100020"]["Value"][0]})
print("search by patient", len(found))
meta = c.retrieve_series_metadata(st, se)
print("metadata", len(meta))
ds = c.retrieve_series(st, se)
print("retrieve series", len(ds), ds[0].SOPInstanceUID, ds[0].file_meta.TransferSyntaxUID)
sop = ds[0].SOPInstanceUID
one = c.retrieve_instance(st, se, sop)
print("retrieve instance", one.SOPInstanceUID == sop, one.Rows, one.Columns)
frames = c.retrieve_instance_frames(st, se, sop, frame_numbers=[1], media_types=(("application/octet-stream", "*"),))
print("frames as stored", len(frames), len(frames[0]))
frames = c.retrieve_instance_frames(st, se, sop, frame_numbers=[1])
print("frames decoded", len(frames), len(frames[0]), "expected", one.Rows * one.Columns * one.BitsAllocated // 8)
uri = next(m for m in meta if m["00080018"]["Value"][0] == sop)["7FE00010"]["BulkDataURI"]
bulk = c.retrieve_bulkdata(uri)
print("bulk pixel data", len(bulk), sum(len(b) for b in bulk))
img = c.retrieve_instance_rendered(st, se, sop, media_types=("image/png",))
print("rendered png", img[:4] == b"\x89PNG", len(img))
c.store_instances([one], study_instance_uid=st)
print("store again ok")
