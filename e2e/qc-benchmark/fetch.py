"""Fetch the public source slides in sources.json, saved at about 2 µm a pixel.

    python fetch.py [LIST.json]        # into $QC_BENCH/src, default sources.json

With SHARD, only that share of the list (see make.py).
"""
import json, os, sys
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("QC_BENCH", "/tmp/qc-bench")
os.environ["PHI_PILOT"] = ROOT  # the pilot's reader saves into <root>/src
from make import shard  # noqa: E402  before the next line: the pilot has a make.py too
sys.path.insert(0, HERE + "/../phi-pilot")
import fetch as pilot  # noqa: E402

if __name__ == "__main__":
    os.makedirs(ROOT + "/src", exist_ok=True)
    jobs = shard(json.load(open(sys.argv[1] if len(sys.argv) > 1 else HERE + "/sources.json")))
    with ThreadPoolExecutor(1) as ex:  # one at a time: a slide takes up to 3 GB while it is read
        list(ex.map(pilot.get, jobs))
