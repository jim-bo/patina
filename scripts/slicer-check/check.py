"""Runs inside 3D Slicer (see run.sh): import over DICOMweb, compare with
the same files read from disk, send results back, load them again."""
import glob
import hashlib
import json
import os
import traceback

import DICOMLib
import DICOMScalarVolumePlugin
import DICOMSegmentationPlugin
import numpy as np
import pydicom
import qt
import slicer
import vtk
from DICOMLib import DICOMUtils
from dicomweb_client.api import DICOMwebClient

WORK = os.environ["WORK"]
SESSION = json.load(open(os.path.join(WORK, "session.json")))
TOKEN = SESSION["token"]
ROOT = f"http://127.0.0.1:7390/api/v1/projects/{SESSION['project']}/dicomweb"
failed = 0
popups = []
# Slicer reports DICOM problems in pop-ups; collect them.
slicer.util.errorDisplay = lambda text, **k: popups.append(f"{text} {k.get('detailedText') or ''}")


def check(good, what):
    global failed
    good = bool(good) and not popups
    failed += not good
    print(("ok   " if good else "FAIL ") + what, *popups, flush=True)
    popups.clear()


def open_study(study):
    """What Slicer does with a slicer:// link from a web page."""
    endpoint = qt.QUrl.toPercentEncoding(ROOT).data().decode()
    slicer.app.urlReceived(
        f"slicer://viewer/?studyUID={study}&access_token={TOKEN}&dicomweb_endpoint={endpoint}"
    )


def series_of(study):
    return list(slicer.dicomDatabase.seriesForStudy(study))


def modality(series):
    return slicer.dicomDatabase.fileValue(slicer.dicomDatabase.filesForSeries(series)[0], "0008,0060")


def summary(series):
    """Load a series; its voxels, where they are, and its segments."""
    out = []
    for node_id in DICOMUtils.loadSeriesByUID([series]):
        n = slicer.mrmlScene.GetNodeByID(node_id)
        if n is None:
            continue
        if n.IsA("vtkMRMLScalarVolumeNode"):
            a = slicer.util.arrayFromVolume(n)
            m = vtk.vtkMatrix4x4()
            n.GetIJKToRASMatrix(m)
            place = [m.GetElement(i, j) for i in range(3) for j in range(4)]
            out.append((a.shape, str(a.dtype), hashlib.sha256(a.tobytes()).hexdigest(), place))
        elif n.IsA("vtkMRMLSegmentationNode"):
            for s in n.GetSegmentation().GetSegmentIDs():
                image = slicer.vtkOrientedImageData()
                n.GetBinaryLabelmapRepresentation(s, image)
                scalars = image.GetPointData().GetScalars()
                data = vtk.util.numpy_support.vtk_to_numpy(scalars).tobytes() if scalars else b""
                out.append((image.GetExtent(), hashlib.sha256(data).hexdigest()))
    return out


def screenshot(name):
    slicer.util.selectModule("Volumes")  # closes the DICOM browser
    slicer.util.resetSliceViews()
    slicer.app.processEvents()
    slicer.util.mainWindow().grab().save(f"{WORK}/shots/{name}.png")


def make_results(volume):
    """A segmentation and a processed copy of `volume`, exported as DICOM."""
    tree = slicer.vtkMRMLSubjectHierarchyNode.GetSubjectHierarchyNode(slicer.mrmlScene)
    study = tree.GetItemParent(tree.GetItemByDataNode(volume))
    values = slicer.util.arrayFromVolume(volume)
    seg = slicer.mrmlScene.AddNewNodeByClass("vtkMRMLSegmentationNode", "Made in Slicer")
    seg.SetReferenceImageGeometryParameterFromVolumeNode(volume)
    segment = seg.GetSegmentation().AddEmptySegment("bright", "bright")
    bright = (values > np.percentile(values, 98)).astype(np.uint8)
    slicer.util.updateSegmentBinaryLabelmapFromArray(bright, seg, segment, volume)
    half = slicer.modules.volumes.logic().CloneVolume(slicer.mrmlScene, volume, "Halved in Slicer")
    slicer.util.updateVolumeFromArray(half, (values // 2).astype(np.int16))
    source = slicer.dicomDatabase.fileForInstance(volume.GetAttribute("DICOM.instanceUIDs").split()[0])
    header = pydicom.dcmread(source, stop_before_pixels=True)
    results = {}
    for node, plugin in (
        (half, DICOMScalarVolumePlugin.DICOMScalarVolumePluginClass()),
        (seg, DICOMSegmentationPlugin.DICOMSegmentationPluginClass()),
    ):
        item = tree.GetItemByDataNode(node)
        tree.SetItemParent(item, study)
        folder = f"{WORK}/made/{node.GetClassName()}"
        os.makedirs(folder, exist_ok=True)
        exportables = plugin.examineForExport(item)
        for e in exportables:
            e.directory = folder
            if node is half:
                for t in ("PatientID", "PatientName", "StudyInstanceUID", "StudyID", "StudyDate", "StudyTime"):
                    e.setTag(t, str(header.get(t, "")))
        problem = plugin.export(exportables)
        files = [f for f in glob.glob(folder + "/**/*", recursive=True) if os.path.isfile(f)]
        check(exportables and not problem and files, f"exported {node.GetName()}: {len(files)} files {problem}")
        results[node.GetName()] = files
    return results


def send(files):
    """Through the Send window, as a person would."""
    s = qt.QSettings()
    s.setValue("DICOM/Send/Protocol", "DICOMweb")
    s.setValue("DICOM/Send/URL", ROOT)
    s.setValue(DICOMUtils.GLOBAL_DICOMWEB_USER_KEY, "token")
    s.setValue(DICOMUtils.GLOBAL_DICOMWEB_PASSWORD_KEY, TOKEN)
    dialog = DICOMLib.DICOMSendDialog(files)
    dialog.onOk()
    sent = not dialog.visible  # it stays open when sending fails
    dialog.close()
    for key in (DICOMUtils.GLOBAL_DICOMWEB_USER_KEY, DICOMUtils.GLOBAL_DICOMWEB_PASSWORD_KEY):
        s.remove(key)
    return sent


def main():
    slicer.util.selectModule("DICOM")
    client = DICOMwebClient(url=ROOT, headers={"Authorization": "Bearer " + TOKEN})
    studies = [s["0020000D"]["Value"][0] for s in client.search_for_studies()]
    check(studies, f"{len(studies)} studies found")

    DICOMUtils.openTemporaryDatabase(WORK + "/slicer-db/web")
    web, source = {}, None
    for study in studies:
        open_study(study)
        found = series_of(study)
        check(found, f"study {study}: {len(found)} series imported")
        for s in found:
            # Structured reports have no picture; the import is the check.
            if modality(s) == "SR":
                continue
            web[s] = summary(s)
            check(web[s], f"{modality(s)} {s} loaded, {len(slicer.dicomDatabase.filesForSeries(s))} files")
            screenshot(f"{modality(s)}-{s[-8:]}")
            shape = web[s][0][0] if web[s] else ()
            if source is None and modality(s) in ("CT", "MR") and len(shape) == 3 and shape[0] > 5:
                source = (study, s)
    slicer.mrmlScene.Clear()

    DICOMUtils.openTemporaryDatabase(WORK + "/slicer-db/disk")
    DICOMUtils.importDicom(WORK + "/data/dicom/studies")
    for s, was in web.items():
        check(summary(s) == was, f"{modality(s)} {s} is the same from disk")
    slicer.mrmlScene.Clear()

    if source is None:
        check(False, "a CT or MR stack to work on")
        return
    study, series = source
    volume = slicer.mrmlScene.GetNodeByID(DICOMUtils.loadSeriesByUID([series])[0])
    made = make_results(volume)
    for name, files in made.items():
        check(send(files), f"sent {name}")
    slicer.mrmlScene.Clear()

    # A fresh database, so everything comes from the server.
    DICOMUtils.openTemporaryDatabase(WORK + "/slicer-db/again")
    open_study(study)
    for name, files in made.items():
        header = pydicom.dcmread(files[0], stop_before_pixels=True)
        s = header.SeriesInstanceUID
        back = slicer.dicomDatabase.filesForSeries(s)
        check(header.StudyInstanceUID == study and len(back) == len(files), f"{name} is in the study: {len(back)} files")
        pixels = lambda fs: {d.SOPInstanceUID: d.PixelData for d in map(pydicom.dcmread, fs)}
        check(pixels(back) == pixels(files), f"{name} came back with the same pixels")
        check(summary(s), f"{name} loads again")


try:
    main()
except Exception:
    failed += 1
    print("FAIL", traceback.format_exc(), flush=True)
print(f"done, {failed} failed", flush=True)
slicer.util.exit()
