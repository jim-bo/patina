# Which processors and graphics cards each method runs on

Every method in Patina runs on an ordinary processor. This page says which also run on an NVIDIA GPU or the GPU of a Mac, and whether anyone has checked the results there. A GPU that calculates wrongly gives no error ([it has happened](https://github.com/jim-bo/patina/issues/544)), so "it ran" is not enough.

**Last checked against the code: 2026-12-29.**

| Word | Meaning |
| --- | --- |
| **Tested** | It ran there with the real model on real images, and the results agree with a reference. The date links to [the test](#the-tests) |
| **Untried** | The code for it is there. We have no record of anyone running it, so it may fail or give wrong results |
| **No** | It can't use that GPU, and works on the processor instead |

## Methods that can use a GPU

| Method | Processor | NVIDIA GPU | Mac GPU (Metal) | GPU code |
| --- | --- | --- | --- | --- |
| [Cell detection](analysis.md), StarDist for H&E | Tested | [Tested 2026-12-25](#the-tests) | [Tested 2026-12-28](#the-tests), slower than the processor | candle |
| [Cell types on H&E](analysis.md#the-types-kongnet-gives), KongNet | Tested | [Tested 2026-12-29](#the-tests) | [Tested 2026-12-28](#the-tests), slower than the processor | candle |
| Cell detection, StarDist for fluorescence | Tested | Untried | Untried | candle |
| Cell detection, Cellpose-SAM | Tested | [Tested 2026-12-25](#the-tests) | [Tested 2026-12-28](#the-tests), slower than the processor | candle |
| [Embedding slides](compute.md#embedding-slides), DINOv2 small | Tested | [Tested 2026-12-25](#the-tests) | [Tested 2026-12-28](#the-tests) | candle |
| Embedding slides, UNI2-h and CONCH v1.5 | Tested | Untried | Untried | candle |
| Embedding slides, [an encoder you trained](training.md#4-use-the-model) | Tested | [Tested 2026-12-25](#the-tests), on H&E only | Untried | candle |
| [Pixel classifier](pixel-classifier.md) with DINOv2 small | Tested | Untried | Untried | candle |
| [Predicting an outcome from slides](slide-prediction.md) | Tested, on made-up data | Untried | Untried | candle |
| [Outlining anatomy on CT](anatomy.md), default network | Tested | [Tested 2026-12-27](#the-tests), through Vulkan | [Tested 2026-12-28](#the-tests) | Patina's own |
| Outlining anatomy on CT, `--fast` | Tested | Untried | Ran 2026-12-28; only its time was noted | Patina's own |
| [Training an encoder](training.md) | Tested | [Tested 2026-12-25](#the-tests), one GPU | No, it is written for CUDA | PyTorch |

**What the GPU code means for you:**

- **candle** needs a build made for the GPU: `patina-server` with `--features cuda` or `--features metal` ([how](analysis.md#on-a-gpu)). **The Mac app and the server image are built without either**, so there these methods use the processor. So do the pixel classifier and outcome prediction, which run in the `patina` program: it has no GPU option yet.
- **Patina's own** code is in every build. It uses Metal on a Mac, and Vulkan, not CUDA, on Linux and Windows. It checks the GPU before each run, and goes back to the processor if the numbers are wrong. Containers may [need a setting](anatomy.md#what-it-needs) before they offer Vulkan.
- **PyTorch** runs in Python beside Patina, with CUDA.

## Methods that use the processor only

| Method | What it runs on |
| --- | --- |
| [Nuclei by threshold](analysis.md#models) | Patina's own code, no model |
| Any ONNX model you add as a detector | tract |
| Measuring cells | Patina's own code |
| [Pixel classifier](pixel-classifier.md) by stain colour and texture | Patina's own code |
| [Slide QC](workflows.md#slide-qc) | Patina's own code, and small models run with rten |
| [Quality checks for multiplex slides](multiplex-qc.md) | Patina's own code |
| [PHI check](phi.md) | Patina's own code, and text recognition with ocrs, on rten |
| [Registration](compare.md) | Patina's own code |
| [Features of an outline on CT](features.md) and [cohort studies](cohorts.md) | Patina's own code |
| [Finding a lesion on the next CT](follow-up.md) | Patina's own code, no model |
| [Distances between cells](spatial.md) | Patina's own code, no model |
| [Cellular neighbourhoods](neighbourhoods.md) | Patina's own code, no model |
| [UMAP and other plots](explore.md) | Patina's own code |

[Outside methods](outside-methods.md) bring their own code, so each decides for itself. `lymph-node-metastasis` uses PyTorch: tested on a processor and, on 2026-12-30, on the GPU of an Apple M4 Pro. There it took 3 to 8 seconds a slide on four CAMELYON16 slides, gave the same counts, and no patch's score differed by more than 0.000005. Its Linux packages have no CUDA.

## The tests

Each compares the GPU with Patina on a processor, unless it says otherwise.

| Date | Method | Hardware | Result | GPU | Processor |
| --- | --- | --- | --- | --- | --- |
| 2026-12-25 | StarDist for H&E, a 1 mm square | NVIDIA L4 (CUDA); 8 cores | The same 4,764 cells | 1.5 s | 18 s |
| 2026-12-25 | Cellpose-SAM, a 250 µm square | The same | The same 251 cells, after a fix. The lock that lets one network at a time use the GPU was added after this run | 3.7 s | 88 s |
| 2026-12-25 | DINOv2 small, 132 tiles | The same | Numbers within 0.00003 | 0.6 s | 16 s |
| 2026-12-25 | Training from DINOv2 small, 300 steps | NVIDIA L4 (CUDA) | Stopped halfway and continued: weights within 0.00002 of a run that never stopped | Not noted | Not run |
| 2026-12-25 | Training OpenMidnight's full-size network, 200 steps, then embedding with it in Patina | NVIDIA RTX PRO 6000 (CUDA) | Patina's numbers within 0.00006 of PyTorch's. Says nothing about how good the model is | 1.02 s a step | Not run |
| 2026-12-27 | Anatomy on CT, default network, ten series | NVIDIA L4 (Vulkan); 4 cores of another machine | At most 0.003% of voxels differ | 8 to 14 s a series | 22 to 150 s a series |
| 2026-12-28 | Anatomy on CT, default network, ten series | Mac with an M4 Pro (Metal) | At most 0.003% of voxels differ | 63 s for all ten | 247 s for all ten |
| 2026-12-28 | StarDist for H&E, a 1 mm square | Mac with an M4 Pro, 14 cores (Metal) | The same 4,764 cells | 5.1 s | 3.5 s |
| 2026-12-28 | Cellpose-SAM, a 250 µm square | The same | The same 251 cells | 14.6 s | 10.2 s |
| 2026-12-28 | KongNet, a 500 µm square | The same | The same 953 cells, each with the same type | 64 s | 23 s |
| 2026-12-28 | DINOv2 small, 132 tiles | The same | Numbers within 0.00003 | 1.8 s | 2.2 s |
| 2026-12-29 | KongNet, eight tiles, against PyTorch on a processor | NVIDIA L4 (CUDA) | Numbers within 0.00005 | 2 s a tile, starting up included | Not run |
| 2026-12-29 | KongNet, a 500 µm square | NVIDIA L4 (CUDA); 8 cores | As many cells, 953 | 9.6 s | 69 s |
| 2026-12-29 | KongNet, four images of melanoma, 230 µm wide | NVIDIA L4 (CUDA); 4 cores of another machine | The same 1,675 cells, each with the same type | About 9 s | 85 s |

More about them: [cells and embedding](analysis.md#on-a-gpu), [training](training.md), [anatomy](anatomy.md#what-it-needs).

**On processors**, each method's page says what it was compared with, such as the original Python program. The ones we know of were made on Linux. On a Mac, candle does part of its work with Apple's Accelerate library. On the same public slide, its processor found as many cells as Linux did with StarDist (4,764) and Cellpose-SAM (251).

## Worth testing next

The most useful first:

1. **Why candle is slower on a Mac's GPU than on its processor.** The results agree, but until it is faster there is no reason to offer it in the Mac app.
2. **UNI2-h and CONCH v1.5 on an NVIDIA GPU.** Whole slides need one: on four processor cores a tile takes 2 to 5 seconds.
3. **Cellpose-SAM on an NVIDIA GPU again**, with several jobs at once, now that the lock is in.
4. **Outcome prediction on an NVIDIA GPU.** Training takes hours on a processor. It needs a GPU option in the `patina` program first.
5. **The other half of what is there:** StarDist for fluorescence and anatomy with `--fast` on an NVIDIA GPU, AMD and Intel GPUs for anatomy, and training on several GPUs.

## Adding a result

[`device_check`](https://github.com/jim-bo/patina/blob/main/crates/patina-server/examples/device_check.rs) runs StarDist for H&E, Cellpose-SAM, KongNet and DINOv2 small on one slide, and compares two devices; [`check-networks-mac.sh`](https://github.com/jim-bo/patina/blob/main/scripts/check-networks-mac.sh) does all of it on any Mac. [`time-anatomy-mac.sh`](https://github.com/jim-bo/patina/blob/main/scripts/time-anatomy-mac.sh) does it for anatomy on any Mac.

- **A new method** gets a row in the pull request that adds it, with "Untried" where nobody has run it.
- **Write "Tested"** only after comparing results with the processor or the original program, and add a row to [the tests](#the-tests): date, hardware, what was compared, how far apart, and both times.
- **When the code that does the calculation changes**, test again, or write "Untried since" and the date.
