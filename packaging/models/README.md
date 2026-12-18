# Local AI models (not committed, not bundled)

PhotoCraft runs four local models: **LaMa**, the Remove tool's fast Generative AI fill (options
bar › Mode: Auto / Generative AI On / Generative AI Off, Model: LaMa), **Manga LaMa**, the same
network trained on manga, **Depth Anything 3**, which makes a Blur layer's depth map, and **OSOR**, which sees the object under the stroke and removes it in
about a second (Model: OSOR; also in Edit › Generative Fill…). They run on this computer through
**ONNX Runtime**, on Windows on the GPU through **DirectML** (any DirectX 12 GPU), otherwise on the
CPU. Neither the model nor the runtime is in this repository or in a release: PhotoCraft loads them
at run time when they are installed, and without them the Remove tool uses its patch fill (Auto)
or says what is missing (Generative AI On). The options bar shows "AI model not installed" with
the folders it looked in.

## Install (Windows)

Put these files in a `models` folder next to `photocraft.exe` (or next to the executable itself,
or in the settings folder's `models`, `%APPDATA%\Photocraft\models`):

| File | Size | Where to get it | Licence |
|---|---|---|---|
| `lama_fp32.onnx` | 208 MB | [Carve/LaMa-ONNX](https://huggingface.co/Carve/LaMa-ONNX) (`lama_fp32.onnx`), an export of big-lama from [advimman/lama](https://github.com/advimman/lama) | Apache-2.0 |
| `lama-manga.onnx` (optional) | 207 MB | [mayocream/lama-manga-onnx](https://huggingface.co/mayocream/lama-manga-onnx), an export of [dreMaz/AnimeMangaInpainting](https://huggingface.co/dreMaz/AnimeMangaInpainting) | Apache-2.0 |
| `da-v3-mono-large_fp16_opset21_optimized.onnx` (optional) | 688 MB | [Jens-Duttke/Depth-Anything-3-MONO-ONNX](https://huggingface.co/Jens-Duttke/Depth-Anything-3-MONO-ONNX), an export of [DA3MONO-LARGE](https://huggingface.co/depth-anything/DA3MONO-LARGE) | Apache-2.0 |
| `osor-sdxl/` (optional) | 2.8 GB | exported once, see [OSOR](#osor-remove-tool--model-osor-edit--generative-fill) | CreativeML Open RAIL++-M (OSOR, SDXL); MIT (VAE) |
| `onnxruntime.dll`, `onnxruntime_providers_shared.dll` | 21 MB | the [`onnxruntime-directml`](https://pypi.org/project/onnxruntime-directml/) package (1.17 or later; checked with 1.24.4), folder `onnxruntime/capi/` of the wheel (a zip) | MIT |
| `DirectML.dll` | 18 MB | the same folder of the same package | [Microsoft DirectML licence](https://www.nuget.org/packages/Microsoft.AI.DirectML/) (redistributable) |

Keep the licence texts next to them (`LICENSE` and `ThirdPartyNotices.txt` from the wheel, the
model card's Apache-2.0 notice).

`PHOTOCRAFT_MODEL_DIR` names another folder to look in first; `ORT_DYLIB_PATH` names the runtime
library directly (ONNX Runtime's own convention).

## What happens at run time

- Picking the Remove tool starts loading the model in the background (about 12–15 s the first time
  on an RTX 5070: the graph is rewritten for DirectML in memory and compiled for the GPU), unless
  Mode is Generative AI Off. The options bar says "Loading the AI model…" meanwhile.
- A removal crops a square of at least 512 pixels around each part of the stroke, scales it to the
  model's 512 × 512 and back, and changes only the stroke's pixels: about 0.2 s per part on the GPU,
  several seconds on the CPU.
- Options bar › Quality: High runs LaMa at 1024 × 1024 instead (the model is made size-free when
  it loads), so a hole up to 896 pixels across is filled 1:1: large removals come out sharper
  (on an RTX 5070 Laptop a 700 × 420 hole kept 61 % of its surroundings' sharpness instead of 43 %,
  1.3 s), at about four times the work per run.
- Auto uses the model for layer pixels of RGB and Grayscale images with opaque surroundings and the
  patch fill otherwise (masks, channels, CMYK, Lab, transparent areas); the command's result says
  which (`"fill": "generative"` or `"patch"`).

## Manga LaMa (Remove tool › Model: Manga LaMa)

LaMa's large model trained further on manga and anime pages ([dreMaz/AnimeMangaInpainting](https://huggingface.co/dreMaz/AnimeMangaInpainting),
exported to ONNX as [mayocream/lama-manga-onnx](https://huggingface.co/mayocream/lama-manga-onnx),
Apache-2.0): `lama-manga.onnx` (207 MB) next to `lama_fp32.onnx`. As fast as LaMa, and better on
line art and screentones. Without it, Auto uses LaMa.

## Depth Anything 3 (Blur adjustment layer › Make Depth Map)

Guesses from the picture alone how far away everything beneath a Blur layer is, and puts it in the
layer's second mask (`layer.blur.depthMap`): near is black and stays sharp, far is white and blurs.
The picture is stretched to a square of at most 1036 pixels for the model; the map is enlarged
along the picture's own edges. Needs about 1.7 GB of graphics memory (with less it tries smaller
squares; without a DirectX 12 GPU it runs on the CPU) and is unloaded a minute after its last use.
The smaller `da-v3-mono-large_q4f16_opset21_optimized.onnx` is used when only that one is there.

## OSOR (Remove tool › Model: OSOR, Edit › Generative Fill)

[OSOR](https://github.com/Zhouqm-Git/osor) (One-Step Object Removal, ECCV 2026) is SDXL
inpainting fine-tuned to remove the object it sees under the mask in a single step, continuing the
background behind it (and its shadow), where LaMa smudges. It is shown what is under the stroke,
so it removes what it judges to be an object there: on plain texture (a patch of hatching, a sole's
pattern) it may keep it, and LaMa is the better choice. Its weights are under the CreativeML
Open RAIL++-M licence, whose use restrictions apply to what you make with it.

It needs a **DirectML GPU with 8 GB** (it runs on the GPU only: its weights are int8 and fp16).
On an RTX 5070 Laptop it loads in about 13 s, once, and removes in 0.3–2 s per part of a stroke
(a 512 × 512 crop: slower the less graphics memory is free; PhotoCraft unloads LaMa first and OSOR
itself two minutes after its last use). Larger crops (768, 1024) kept the GPU busy longer than
Windows allows and reset it, so a large hole is shrunk to 512 and back.

Export it once (CPU only, about 20 minutes, about 12 GB of RAM; Python as below):

1. Export SDXL inpainting's text encoder and VAE with `export_sdxl_inpaint.py` (it also writes a
   UNet, which OSOR doesn't need):
   `.venv/Scripts/python packaging/models/export_sdxl_inpaint.py diffusers/stable-diffusion-xl-1.0-inpainting-0.1 <work>/sdxl-inpainting`
2. Download OSOR's `osor-sdxlinpainting/weights/sdxlinpainting_phase2.pth` (3.1 GB) from
   [QinmingZhou/OSOR](https://huggingface.co/QinmingZhou/OSOR), and SDXL inpainting's
   `unet/config.json` and `unet/diffusion_pytorch_model.fp16.safetensors` (5.1 GB).
3. `.venv/Scripts/python packaging/models/export_osor_sdxl.py <sdxl-inpainting-download> sdxlinpainting_phase2.pth <work>/sdxl-inpainting <work>/osor`

Then make `<models>/osor-sdxl` with `osor8.onnx` + `.data` (2.6 GB) and `model.json` from
`<work>/osor`, and `vae16_encoder.onnx`, `vae16_decoder.onnx` with their `.data` from
`<work>/sdxl-inpainting` (the SDXL VAE made safe in fp16,
[SDXL-VAE-FP16-Fix](https://huggingface.co/madebyollin/sdxl-vae-fp16-fix), MIT).
`PHOTOCRAFT_OSOR_MODEL` names another folder.

OSOR replaced the Stable Diffusion inpainting models (SDXL, Anything 4.0) PhotoCraft ran before
(2026-12-08): 25 denoising steps took 10–75 s a fill and drew new things into the hole more often
than they removed the old. A saved choice of "Diffusion" now means OSOR.

Other platforms: the same files from the plain `onnxruntime` package for macOS
(`libonnxruntime.dylib`) or Linux (`libonnxruntime.so`); the model then runs on the CPU.
