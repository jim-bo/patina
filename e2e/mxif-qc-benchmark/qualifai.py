"""python qualifai.py MODELS_DIR SLIDE ...   Runs QUALIFAI's five published classifiers on every area.

QUALIFAI (Andhari 2024): code and weights are CC BY 4.0, https://zenodo.org/records/12699470.
Its weights are Keras files; they are read here with plain PyTorch, so no TensorFlow.
As its authors do: an area is shown as 512 x 512 px at 0.65 µm, 8 bits, stretched between
the 2nd and 97th percentiles. Theirs are of the whole image. Here they are of the slide's
tissue, because on a small biopsy the whole slide is mostly glass and everything else turns
white; `STRETCH=slide` does it their way. Four models look at the nuclear stain. The fifth,
antibody aggregates, looks at a marker's band: the one with specks drawn on it, and the same
band of the same area without them.
Left out: their last step, which compares each area with a stored set of examples.
"""
import glob, json, os, sys
import h5py, numpy as np, torch, torch.nn.functional as F
from make import items
from remote import ROOT

torch.set_num_threads(int(os.environ.get("THREADS", 4)))
MEAN = torch.tensor([103.939, 116.779, 123.68])[None, :, None, None]


class Net:
    def __init__(self, path):
        with h5py.File(path, "r") as f:
            c = f.attrs["model_config"]
            c = json.loads(c if isinstance(c, str) else c.decode())
            self.w = {}

            def keep(n, o):
                if isinstance(o, h5py.Dataset):
                    self.w.setdefault(n.split("/")[-2], {})[n.split("/")[-1].split(":")[0]] = torch.tensor(o[()])

            f["model_weights"].visititems(keep)
        self.layers = list(self.flat(c["config"]["layers"]))

    def flat(self, ls):
        for l in ls:
            if l["class_name"] in ("Functional", "Model", "Sequential"):
                yield from self.flat(l["config"]["layers"])
            else:
                yield l["class_name"], l["config"]

    def __call__(self, x):
        for t, c in self.layers:
            w = self.w.get(c.get("name"), {})
            if t == "Conv2D":
                x = F.conv2d(x, w["kernel"].permute(3, 2, 0, 1), w["bias"], padding=c["padding"])
            elif t == "MaxPooling2D":
                x = F.max_pool2d(x, 2, 2)
            elif t == "Flatten":
                x = x.permute(0, 2, 3, 1).flatten(1)
            elif t == "GlobalAveragePooling2D":
                x = x.mean((2, 3))
            elif t == "Dense":
                x = x @ w["kernel"] + w["bias"]
            elif t == "BatchNormalization":
                x = (x - w["moving_mean"]) / torch.sqrt(w["moving_variance"] + c["epsilon"]) * w["gamma"] + w["beta"]
            elif t not in ("InputLayer", "Dropout"):
                raise SystemExit("unknown layer " + t)
            a = c.get("activation")
            if a == "relu":
                x = F.relu(x)
            elif a == "sigmoid":
                x = torch.sigmoid(x)
            elif a not in (None, "linear"):
                raise SystemExit("unknown activation " + a)
        return x.float()


def shown(px, lo, hi):
    x = torch.tensor(px[None, None].astype("f4"))
    x = F.interpolate(x, (512, 512), mode="bilinear", antialias=True, align_corners=False)
    return torch.floor(((x - lo) / max(hi - lo, 1)).clamp(0, 1) * 255).expand(-1, 3, -1, -1) - MEAN


def main(folder, slides):
    way = os.environ.get("STRETCH", "tissue")
    nets = {os.path.basename(p).split("_class")[0]: Net(p) for p in sorted(glob.glob(f"{folder}/*classification*.hdf5"))}
    assert len(nets) == 5, list(nets)
    for s in slides:
        low = np.load(f"{ROOT}/{s}_low.npy")
        if way == "tissue":
            from fetch import tissue

            t = tissue(low)
            ends = [np.percentile(c[t][::3], [2, 97]) for c in low]
        else:
            ends = [np.percentile(c[::4, ::4], [2, 97]) for c in low]
        out = []
        # Half precision where the processor has it: the same answers to 3 digits, in half the time.
        with torch.no_grad(), torch.autocast("cpu", torch.bfloat16):
            todo = list(items(s))
            speck = {it["area"]: it["band"] for it, _ in todo if it["kind"] == "specks"}
            for it, px in todo:
                x = shown(px[0], *ends[0])
                r = {n: float(f(x)[0, 0]) for n, f in nets.items() if n != "Antibody_aggregates"}
                if it["kind"] in ("plain", "specks") and it["area"] in speck:
                    b = speck[it["area"]]
                    r["Antibody_aggregates"] = float(nets["Antibody_aggregates"](shown(px[b], *ends[b]))[0, 0])
                out.append({**it, "p": r})
        json.dump(out, open(f"{ROOT}/{s}_qualifai_{way}.json", "w"))
        print(s, len(out), flush=True)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
