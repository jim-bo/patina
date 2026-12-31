"""Write the catalog entries for the HTAN images at NCI's General Commons.

    python3 -I scripts/make-general-commons-entries.py list DIR
    PATINA_STREAM_CACHE=off cargo run --release -p patina-slide --example stream-info \\
        < DIR/addresses.txt > DIR/opened.tsv
    python3 -I scripts/make-general-commons-entries.py write DIR

`list` asks the General Commons for its files and images, without signing in,
and keeps the addresses of those that are whole slides. `stream-info` opens
each one, so that only slides Patina can show are listed; it takes about two
hours for the 7,374 files. `write` makes the entries and their tables.
"""

import collections
import csv
import json
import re
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from filter_terms import known  # noqa: E402

ROOT = HERE.parent / "catalog"
API = "https://general.datacommons.cancer.gov/v1/graphql/"
STUDY = "phs002371_image"
CHECKED = "2026-12-30"
OVERVIEW = "Rozenblatt-Rosen et al. 2020, https://doi.org/10.1016/j.cell.2020.03.053"
PAGE = 2000
FIELDS = {
    "files": "file_id file_name file_size md5sum file_url_in_cds participant_ids",
    "images": "file_id license imaging_equipment_model organ_or_tissue",
}
COLUMNS = ["series", "case", "slide", "size", "md5", "file", "action", "stain", "organ",
           "scanner", "mpp", "width", "height", "channels"]
# Words of the listing for something that nobody filled in.
EMPTY = {"", "not reported", "unknown", "not applicable", "not specified in data"}

# The atlas of a patient, by the start of the HTAN number.
ATLAS = {
    "HTA1": "htapp", "HTA3": "bu", "PCGA": "bu", "HTA4": "chop", "HTA5": "dfci", "HTA6": "duke",
    "HTA7": "hms", "HTA8": "msk", "HTA9": "ohsu", "HTA10": "stanford", "HTA11": "vanderbilt",
    "HTA12": "wustl", "HTA13": "tnp-sardana", "HTA14": "tnp-tma", "HTA15": "srrs",
}

# The listing gives a biopsy's number for the patient's in 26 cases, such as
# HTA3_50412_6902083 for a biopsy of HTA3_50412, and one slide the wrong patient.
# HTAN's portal says which specimen each image shows, and so whose it is
# (make-htan-portal-tables.py).
with (ROOT / "clinical" / "copies" / "htan-portal-slides.tsv").open(encoding="utf-8") as listed:
    PATIENTS = {r["series"]: r["HTANParticipantID"] for r in csv.DictReader(listed, delimiter="\t")}

# What each entry is: title, organs when the listing names none, and what a
# reader needs to know beyond the numbers.
ENTRIES = {
    "htan-bu-he": ("HTAN Boston University: lung, H&E", [], "From the Lung Pre-Cancer Atlas: lesions before cancer, and early cancers."),
    "htan-bu-multiplex": ("HTAN Boston University: lung, multiplex", [],
                          "Whole sections in 8 channels, and two regions from imaging mass cytometry."),
    "htan-chop-multiplex": ("HTAN CHOP: childhood tumours, multiplex", [],
                            "Whole sections of childhood tumours in 42 or 57 channels. The source names the site for "
                            "4 of the images only."),
    "htan-dfci-multiplex": ("HTAN DFCI: melanoma and breast cancer, multiplex", [],
                            "Tissue microarray cores and regions of 8 to 59 channels."),
    "htan-duke-cores": ("HTAN Duke: breast tissue microarray cores, H&E", [],
                        "Single cores from the atlas of ductal carcinoma in situ (DCIS). The source's two lists of "
                        "patients disagree on who had invasive carcinoma, so no diagnosis is given here. Some cores "
                        "show seams where the camera fields were joined."),
    "htan-duke-he": ("HTAN Duke: breast sections, H&E", [],
                     "From the atlas of ductal carcinoma in situ (DCIS). The source's two lists of patients disagree "
                     "on who had invasive carcinoma, so no diagnosis is given here."),
    "htan-duke-multiplex": ("HTAN Duke: breast, multiplexed ion beam imaging", [],
                            "Regions of about 0.5 mm in 43 or 45 channels, from the atlas of ductal carcinoma in situ "
                            "(DCIS). The source's two lists of patients disagree on who had invasive carcinoma, so no "
                            "diagnosis is given here."),
    "htan-hms-he": ("HTAN Harvard: colorectal, fallopian tube and skin, H&E", [],
        "Some files have a blurred or blank block in a corner: it is in the file."),
    "htan-hms-multiplex": ("HTAN Harvard: colorectal, fallopian tube and skin, multiplex", [],
                           "Whole sections and tissue microarray cores in 16 to 61 channels. "
                           + "16 of them are also at the Imaging Data Commons, listed here as HTAN-HMS."),
    "htan-htapp-he": ("HTAN HTAPP: breast cancer, H&E", [], ""),
    "htan-htapp-multiplex": ("HTAN HTAPP: breast cancer and neuroblastoma, multiplexed ion beam imaging", [],
                             "Regions of 1,024 x 1,024 pixels in 49 channels."),
    "htan-msk-multiplex": ("HTAN MSK: colorectal and lung tumours, multiplex", [],
                           "Nearly all are single fields 0.7 to 2 mm wide in 8 channels; 18 are large areas in 14 "
                           "channels and 58 are lung fields from multiplexed ion beam imaging."),
    "htan-ohsu-multiplex": ("HTAN OHSU: breast cancer, multiplex and IHC", [],
                            "Regions and biopsies in 3 to 60 channels, and 71 whole sections with one brown "
                            "immunohistochemical stain, whose marker the source doesn't name. "
                            "Some are also at the Imaging Data Commons, listed here as HTAN-OHSU."),
    "htan-srrs-he": ("HTAN shared specimens (SRRS): colon, lung and skin, H&E", [], ""),
    "htan-stanford-multiplex": ("HTAN Stanford: colon, multiplex", ["colon"],
                                "From the atlas of familial adenomatous polyposis. Another 42 images of this atlas "
                                "are left out: their staining rounds can't be told apart in the file."),
    "htan-tnp-sardana-he": ("HTAN SARDANA: sections of one colorectal cancer, H&E", [],
                            "Serial sections of the same tumour."),
    "htan-tnp-sardana-multiplex": ("HTAN SARDANA: one colorectal cancer in many methods, multiplex", [],
                                   "Sections and regions of the same tumour, imaged by several centres in 10 to 65 "
                                   "channels, with 19 images of tonsil for comparison. "
                                   "One is also at the Imaging Data Commons, listed here as HTAN SARDANA."),
    "htan-tnp-tma-multiplex": ("HTAN TNP: breast cancer tissue microarrays, multiplex", [],
                               "Cores of the same arrays, imaged by several centres in 20 to 55 channels, and 6 "
                               "whole arrays in 3. Cores of tonsil and small intestine are there for comparison."),
    "htan-vanderbilt-he": ("HTAN Vanderbilt: colorectal, H&E", ["colon"],
                           "From the atlas of colorectal polyps and cancer; the source doesn't say which each image "
                           "is. 30 of them hold no smaller copies, so Patina downloads those before it opens them; the same 30 "
                           "open without a download from the Imaging Data Commons, listed here as HTAN-Vanderbilt."),
    "htan-vanderbilt-multiplex": ("HTAN Vanderbilt: colorectal, multiplex", ["colon"],
                                  "From the atlas of colorectal polyps and cancer; the source doesn't say which each "
                                  "image is. 3 to 31 channels."),
    "htan-wustl-he": ("HTAN Washington University: pancreatic cancer, H&E", [],
                      "The same 72 images are at the Imaging Data Commons, listed here as HTAN-WUSTL."),
    "htan-wustl-multiplex": ("HTAN Washington University: pancreas, breast and colon, multiplex", [],
                             "Regions under 2 mm wide from imaging mass cytometry, and larger areas in 18 to 27 "
                             "channels. The 78 from imaging mass cytometry are also at the Imaging Data Commons, "
                             "listed here as HTAN-WUSTL."),
}


def ask(query):
    """The General Commons now and then fails once; the next try works."""
    body = json.dumps({"query": query}).encode()
    for wait in (2, 5, 10, 20, 0):
        try:
            r = urllib.request.Request(API, data=body, headers={"Content-Type": "application/json"})
            with urllib.request.urlopen(r, timeout=90) as answer:
                said = json.load(answer)
            if "errors" not in said:
                return said["data"]
            why = said["errors"][0]["message"]
        except OSError as e:
            why = e
        time.sleep(wait)
    raise SystemExit(f"{API}: {why}")


def everything(what):
    out = []
    while True:
        page = ask(f'{{ {what}(phs_accession:"{STUDY}", first:{PAGE}, offset:{len(out)})'
                   f" {{ {FIELDS[what]} }} }}")[what]
        out += page
        if len(page) < PAGE:
            return out


def address(f):
    return f"crdc://{f['file_id']}/{f['file_name']}"


def is_slide(f):
    """Not the single camera fields of MERFISH and HTAPP's CODEX."""
    at = f["file_url_in_cds"] or ""
    return (f["file_name"].lower().endswith((".svs", ".tif", ".tiff", ".ndpi", ".qptiff"))
            and "merfish" not in at and "htan-dcc-htapp/codex_level_2" not in at)


def listing(to):
    to.mkdir(parents=True, exist_ok=True)
    for what in FIELDS:
        got = everything(what)
        (to / f"{what}.json").write_text(json.dumps(got))
        print(f"{len(got)} {what}")
    files = json.loads((to / "files.json").read_text())
    slides = [address(f) for f in files if is_slide(f)]
    (to / "addresses.txt").write_text("\n".join(slides) + "\n")
    print(f"{len(slides)} slides to open: {to / 'addresses.txt'}")


def said(value):
    value = " ".join((value or "").split())
    return "" if value.lower() in EMPTY else value


def stain_of(atlas, scanner, colour):
    """The listing doesn't give the stain. The colour slides were looked at,
    some of every scanner: H&E, but for the Aperio AT2 ones of OHSU and
    SARDANA, which are brown on blue."""
    if colour:
        brown = atlas in ("ohsu", "tnp-sardana") and "AT2" in scanner
        return "IHC" if brown else "H&E"
    if "Hyperion" in scanner or atlas == "bu" and scanner == "Leica":
        return "Imaging mass cytometry"
    if "MIBI" in scanner:
        return "MIBI"
    return "Multiplex IHC" if "AT2" in scanner else "Multiplex IF"


def slides_of(source):
    files = {f["file_id"]: f for f in json.loads((source / "files.json").read_text())}
    images = {i["file_id"]: i for i in json.loads((source / "images.json").read_text())}
    entries = collections.defaultdict(list)
    left = collections.Counter()
    seen = set()
    # A scan that is there twice, the second time as `_deid`: that copy is kept.
    twice = {}
    for f in files.values():
        name, dot, kind = f["file_name"].rpartition("_deid.")
        if dot:
            twice[f"{name}.{kind}", f["file_size"]] = f["file_id"]
    original = {}
    for f in files.values():
        if copy := twice.get((f["file_name"], f["file_size"])):
            original[copy] = f["file_id"]
    for line in sorted((source / "opened.tsv").read_text().splitlines()):
        url, _, ok, *what = line.split("\t")
        file_id, name = url.removeprefix("crdc://").rsplit("/", 1)
        f, about = files[file_id], images.get(file_id, {})
        if ok != "OK":
            left[f"does not open: {what[0]}"] += 1
            continue
        if f["md5sum"] in seen:
            left["the same file again"] += 1
            continue
        if file_id in original.values():
            left["the same scan is there as _deid"] += 1
            continue
        # The original says more about its specimen than the copy does.
        about = {**about, **{k: v for k, v in images.get(original.get(file_id), {}).items() if not said(about.get(k))}}
        width, height, _, mpp, channels, size = what
        width, height, size = int(width), int(height), int(size)
        if size != int(f["file_size"]):
            raise SystemExit(f"{name}: {size} bytes, listed as {f['file_size']}")
        if not about.get("license", "").startswith("CC BY 4.0"):
            raise SystemExit(f"{name}: licence {about.get('license')}")
        colour = channels in ("rgb", "Red|Green|Blue")
        count = 1 if channels == "rgb" else channels.count("|") + 1
        # Far more bytes than what is shown can fill: all the staining rounds
        # in one image, as time points or without saying which is which.
        if size > 3 * width * height * (3 if channels == "rgb" else 2 * count):
            left["staining rounds that Patina can't tell apart"] += 1
            continue
        seen.add(f["md5sum"])
        (case,) = f["participant_ids"]
        case = PATIENTS.get(file_id, case)
        atlas = ATLAS[case.split("_")[0]]
        # A few give each slide's scanner a number of its own.
        scanner = re.sub(r" SS\d+$", "", said(about.get("imaging_equipment_model")).replace("Built-in microscope", ""))
        stain = stain_of(atlas, scanner, colour)
        # Duke's cores are each one long strip and Vanderbilt's H&E has no
        # smaller copies, so either would be read whole for its first view.
        whole = (atlas == "duke" and name.endswith(".tiff")
                 or atlas == "vanderbilt" and colour and not name.endswith(".ome.tif"))
        group = ("cores" if whole and atlas == "duke" else "he") if stain == "H&E" else "multiplex"
        # The camera's pixel, which Patina leaves out too (#966).
        if mpp == "6.5" and max(width, height) * 6.5 > 100_000:
            mpp = ""
        entries[f"htan-{atlas}-{group}"].append({
            "series": file_id, "case": case, "slide": re.sub(r"(\.ome)?\.\w+$", "", name),
            "size": size, "md5": f["md5sum"], "file": name,
            "action": "download" if whole else "", "stain": stain,
            "organ": said(about.get("organ_or_tissue")), "scanner": "" if scanner == "Leica" else scanner,
            "mpp": f"{float(mpp):.4g}" if mpp else "", "width": width, "height": height,
            "channels": "" if colour else count,
            "unnamed": bool(re.match(r"Channel \d+(\||$)", channels)),
        })
    return entries, left


def number(n, one):
    return f"{n:,} {one}" + ("" if n == 1 else "s")


def write(eid, rows):
    title, organs, note = ENTRIES[eid]
    rows.sort(key=lambda r: (r["case"], r["slide"], r["series"]))
    names = collections.Counter()
    for r in rows:
        names[r["slide"]] += 1
        if names[r["slide"]] > 1:
            r["slide"] += f" ({names[r['slide']]})"
    columns = [c for c in COLUMNS if any(r[c] != "" for r in rows)]
    with (ROOT / "tables" / f"{eid}.tsv").open("w") as f:
        f.write(f"# HTAN images at the General Commons, study {STUDY}, {CHECKED}\n")
        f.write("\t".join(columns) + "\n")
        for r in rows:
            f.write("\t".join(str(r[c]) for c in columns) + "\n")
    stains = [s for s, _ in collections.Counter(r["stain"] for r in rows).most_common()]
    found = collections.Counter(t for r in rows if r["organ"] for t in known("organs", r["organ"]) or [f"?{r['organ']}"])
    organs = organs or [t for t, _ in found.most_common()]
    whole = eid.endswith("-cores")
    patients = len({r["case"] for r in rows})
    opens = ("Patina downloads each file before it opens it" if whole
             else "Slides are read from NCI's servers as you view them")
    parts = [f"{number(len(rows), 'image')} from {number(patients, 'patient')} of the Human Tumor Atlas Network (HTAN)."]
    parts += [note] if note else []
    if unnamed := sum(r["unnamed"] for r in rows):
        parts.append(f"{unnamed} of the files {'does' if unnamed == 1 else 'do'} not name the markers.")
    if no_scale := sum(r["mpp"] == "" for r in rows):
        parts.append("The files give no pixel size." if no_scale == len(rows) else
                     f"{no_scale} of the files {'gives' if no_scale == 1 else 'give'} no usable pixel size.")
    text = " ".join([*parts, f"{opens}; no account is needed."])
    colour = {"H&E", "IHC"} & set(stains)
    modalities = (["brightfield"] if colour else []) + (["multiplex"] if set(stains) - {"H&E", "IHC"} else [])
    q = lambda v: json.dumps(v, ensure_ascii=False)  # noqa: E731
    (ROOT / f"{eid}.toml").write_text(f"""# Written by scripts/make-general-commons-entries.py on {CHECKED}: change the
# script, not this file.
schema = 1
id = {q(eid)}
version = {q(CHECKED)}
title = {q(title)}
homepage = "https://humantumoratlas.org/explore"
citation = {q(OVERVIEW + "; images: NCI General Commons, study " + STUDY)}
licence = "CC-BY-4.0"
licence_note = "Attribution: cite the source above."
terms = "none"
modalities = {q(modalities)}
stains = {q(stains)}
slides = {len(rows)}
size_bytes = {sum(r["size"] for r in rows)}
description = {q(text)}
organs = {q(organs)}
contents = ["slides"]

[source]
adapter = "general-commons"
table = {q(eid + ".tsv")}

[[files]]
match = "{{name}}"
role = "slide"
action = {q("download" if whole else "stream")}
""")
    print(f"{eid}: {len(rows)} images, {patients} patients, {sum(r['size'] for r in rows) / 1e12:.2f} TB, "
          f"{stains}, {dict(found)}, no organ {sum(not r['organ'] for r in rows)}, "
          f"scanners {dict(collections.Counter(r['scanner'] for r in rows))}")


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in ("list", "write"):
        raise SystemExit(__doc__)
    where = Path(sys.argv[2])
    if sys.argv[1] == "list":
        return listing(where)
    entries, left = slides_of(where)
    for eid, rows in sorted(entries.items()):
        write(eid, rows)
    for why, n in left.most_common():
        print(f"left out {n}: {why}")


if __name__ == "__main__":
    main()
