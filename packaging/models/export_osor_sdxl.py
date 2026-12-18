"""Export OSOR (One-Step Object Removal, ECCV 2026: github.com/Zhouqm-Git/osor) on SDXL inpainting
to the ONNX graph PhotoCraft's Remove tool runs (photocraft-ml `osor`).

    python export_osor_sdxl.py <sdxl-inpainting-folder> <osor-phase2.pth> <sdxl-model-dir> <out-dir>

- <sdxl-inpainting-folder>: diffusers/stable-diffusion-xl-1.0-inpainting-0.1 with at least
  `unet/config.json` and `unet/diffusion_pytorch_model.fp16.safetensors` (5.1 GB).
- <osor-phase2.pth>: OSOR's `osor-sdxlinpainting/weights/sdxlinpainting_phase2.pth` (3.1 GB,
  CreativeML Open RAIL++-M): rank-256 LoRA on the UNet's attention, feed-forward and convolution
  layers, and a 5-channel `conv_out` (4 noise channels and an alpha logit).
- <sdxl-model-dir>: PhotoCraft's existing `sdxl-inpainting` model folder, for its text encoder
  (`text_encoder.onnx`), `vocab.json` and `merges.txt`: OSOR's fixed prompt is encoded once here
  and baked into the graph, so PhotoCraft needs no text encoder for it.

Writes to <out-dir>:
- osor16.onnx (+ .data): the whole removal step in fp16 (fp32 inputs and outputs).
  Inputs `latent` (b x 4 x h x w: the picture's VAE latent, scaled by 0.13025), `mask` (b x 1 x h x
  w: the hole at latent resolution, 1 = remove), `noise` (b x 4 x h x w, standard normal) and
  `time_ids` (b x 6: height, width, 0, 0, height, width in pixels). Outputs `latent` (the result's
  latent, already blended with the input by the alpha) and `alpha` (b x 1 x h x w, where the model
  changed the picture).
- osor8.onnx (+ .data, 2.6 GB): osor16 with its large weights in int8, for 8 GB GPUs.
- model.json.

The VAE is PhotoCraft's SDXL VAE (`vae16_*` / `vae_*` in the sdxl-inpainting folder): OSOR keeps
SDXL inpainting's latent space.

The step (OSOR's `inference_enhance.py`): the latent noised to timestep 400, one UNet call with
[noised latent, mask, latent] and the fixed prompt, x0 from the predicted noise, and x0 blended
with the input latent by sigmoid(alpha logit). Runs on the CPU; needs about 12 GB of RAM.
"""

import argparse
import json
import math
import os
import sys

import torch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from export_sdxl_inpaint import export, quantize_int8  # noqa: E402

torch.set_grad_enabled(False)

PROMPT = "Remove the instance of object"
MODEL_T = 400
# SDXL's training schedule (scheduler_config.json: scaled_linear, 0.00085 to 0.012, 1000 steps).
BETA_START, BETA_END, STEPS = 0.00085, 0.012, 1000


def alpha_bar(t):
    betas = torch.linspace(BETA_START**0.5, BETA_END**0.5, STEPS, dtype=torch.float64) ** 2
    return float(torch.cumprod(1.0 - betas, dim=0)[t])


def encode_prompt(model_dir):
    """OSOR's fixed prompt through PhotoCraft's SDXL text encoder: (1 x 77 x 2048, 1 x 1280)."""
    import numpy as np
    import onnxruntime as ort
    from transformers import CLIPTokenizer

    tok = CLIPTokenizer(os.path.join(model_dir, "vocab.json"), os.path.join(model_dir, "merges.txt"))
    ids = tok(PROMPT, padding="max_length", max_length=77, truncation=True, return_tensors="np").input_ids.astype(np.int64)
    s = ort.InferenceSession(os.path.join(model_dir, "text_encoder.onnx"), providers=["CPUExecutionProvider"])
    hidden, pooled = s.run(["prompt_embeds", "text_embeds"], {"input_ids": ids})
    return torch.from_numpy(hidden).float(), torch.from_numpy(pooled).float()


def merged_unet(sdxl_dir, pth):
    """SDXL inpainting's UNet (fp16) with OSOR's LoRA merged into its weights (in fp32, layer by
    layer) and its 5-channel conv_out."""
    from diffusers import UNet2DConditionModel

    unet = UNet2DConditionModel.from_pretrained(sdxl_dir, subfolder="unet", variant="fp16", torch_dtype=torch.float16).eval()
    sd = torch.load(pth, map_location="cpu", weights_only=True, mmap=True)
    sd = {k.replace("module.", "").replace("_orig_mod.", ""): v for k, v in sd.items()}
    modules = dict(unet.named_modules())
    merged = 0
    for key in [k for k in sd if ".lora_A." in k]:
        name = key[len("unet."):].split(".lora_A.")[0]
        a, b = sd[key].float(), sd[key.replace(".lora_A.", ".lora_B.")].float()
        m = modules.get(name)
        if m is None:
            raise SystemExit(f"OSOR has LoRA for {name}, which this UNet doesn't have")
        w = m.weight.data
        r = a.shape[0]
        # lora_alpha = rank, so the scale is 1. Conv: A is r x in x kh x kw, B is out x r x 1 x 1.
        delta = (b.reshape(b.shape[0], r) @ a.reshape(r, -1)).reshape(w.shape)
        m.weight.data = (w.float() + delta).to(w.dtype)
        merged += 1
    old = unet.conv_out
    conv = torch.nn.Conv2d(old.in_channels, 5, old.kernel_size, old.stride, old.padding).to(torch.float16)
    conv.weight.data = sd["unet.conv_out.weight"].to(torch.float16)
    conv.bias.data = sd["unet.conv_out.bias"].to(torch.float16)
    unet.conv_out = conv
    print("merged", merged, "LoRA layers and the 5-channel conv_out", flush=True)
    return unet


class Step(torch.nn.Module):
    def __init__(self, unet, hidden, pooled):
        super().__init__()
        self.unet = unet
        self.register_buffer("hidden", hidden.to(torch.float16))
        self.register_buffer("pooled", pooled.to(torch.float16))
        ab = alpha_bar(MODEL_T)
        self.sa, self.sb = math.sqrt(ab), math.sqrt(1.0 - ab)

    def forward(self, latent, mask, noise, time_ids):
        b = latent.shape[0]
        z = self.sa * latent + self.sb * noise
        z_in = torch.cat([z, mask, latent], dim=1).to(torch.float16)
        t = torch.full((b,), float(MODEL_T), dtype=torch.float16)
        cond = {"text_embeds": self.pooled.expand(b, -1), "time_ids": time_ids.to(torch.float16)}
        out = self.unet(z_in, t, self.hidden.expand(b, -1, -1), added_cond_kwargs=cond, return_dict=False)[0].float()
        eps, logit = out[:, :4], out[:, 4:]
        x0 = (z - self.sb * eps) / self.sa
        alpha = torch.sigmoid(logit)
        return x0 * alpha + latent * (1.0 - alpha), alpha


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("sdxl")
    ap.add_argument("osor")
    ap.add_argument("model_dir")
    ap.add_argument("out")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    hidden, pooled = encode_prompt(a.model_dir)
    print("prompt encoded", tuple(hidden.shape), tuple(pooled.shape), flush=True)
    step = Step(merged_unet(a.sdxl, a.osor), hidden, pooled).eval()
    # Traced at a small size (the sizes stay dynamic): PyTorch's CPU fp16 kernels are slow.
    args = (torch.zeros((1, 4, 32, 32)), torch.zeros((1, 1, 32, 32)), torch.zeros((1, 4, 32, 32)), torch.tensor([[256.0, 256.0, 0.0, 0.0, 256.0, 256.0]]))
    dyn = {k: {0: "b", 2: "h", 3: "w"} for k in ("latent", "mask", "noise", "out_latent", "alpha")}
    dyn["time_ids"] = {0: "b"}
    export(step, args, f"{a.out}/osor16.onnx", ["latent", "mask", "noise", "time_ids"], ["out_latent", "alpha"], dyn)
    del step
    quantize_int8(f"{a.out}/osor16.onnx", f"{a.out}/osor8.onnx")
    meta = {"kind": "osor-sdxl", "prompt": PROMPT, "timestep": MODEL_T, "scaling": 0.13025, "side": 512,
            "source": "Zhouqm-Git/osor sdxlinpainting_phase2 on diffusers/stable-diffusion-xl-1.0-inpainting-0.1"}
    with open(os.path.join(a.out, "model.json"), "w", encoding="utf-8") as f:
        json.dump(meta, f, indent=2)
    print("done", flush=True)


if __name__ == "__main__":
    main()
