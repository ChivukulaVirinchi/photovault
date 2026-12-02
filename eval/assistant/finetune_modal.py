"""Run finetune.py on a Modal GPU and bring back the winner.

    modal run eval/assistant/finetune_modal.py --data train-clean.jsonl
    modal run eval/assistant/finetune_modal.py --data train-clean.jsonl --only 1

Trains each candidate in finetune.py on an A10G, tests it on both test sets
(cases.jsonl and the hand-written cases_natural.jsonl, never trained on)
with llama.cpp on the CPU, and downloads the GGUFs and scorecards into
eval/assistant/out/. Results are also kept on the `smriti-planner` volume,
so a run cut short still has whatever finished.
"""

from pathlib import Path

import os

import modal

HERE = Path(__file__).parent

image = (
    modal.Image.debian_slim(python_version="3.12")
    .apt_install("git", "cmake", "build-essential", "curl")
    .pip_install(
        "torch==2.9.1",
        "transformers==5.23.0",
        "trl==1.18.1",
        "peft==0.21.3",
        "datasets",
        "accelerate",
        "gguf",
        "sentencepiece",
        "protobuf",
        "flash-linear-attention",
    )
    .run_commands(
        "git clone --depth 1 https://github.com/ggml-org/llama.cpp /tmp/llama.cpp",
        "pip install -r /tmp/llama.cpp/requirements/requirements-convert_hf_to_gguf.txt "
        "--no-deps || true",
        "cmake -S /tmp/llama.cpp -B /tmp/llama.cpp/build -DGGML_CUDA=OFF -DLLAMA_CURL=OFF "
        "-DCMAKE_BUILD_TYPE=Release",
        "cmake --build /tmp/llama.cpp/build -j 8 --target llama-server llama-quantize",
    )
    .add_local_file(HERE / "finetune.py", "/root/finetune.py")
    .add_local_file(HERE / "cases.jsonl", "/root/cases.jsonl")
    .add_local_file(HERE / "cases_natural.jsonl", "/root/cases_natural.jsonl")
    .add_local_file(HERE / "tools.json", "/root/tools.json")
)

app = modal.App("smriti-planner", image=image)
volume = modal.Volume.from_name("smriti-planner", create_if_missing=True)


@app.function(gpu=os.environ.get("SMRITI_GPU", "T4"), cpu=8, memory=32768, timeout=6 * 3600, volumes={"/out": volume})
def train(data: bytes, only: int | None = None) -> dict:
    import json
    import subprocess

    Path("/root/train.jsonl").write_bytes(data)
    cmd = ["python", "/root/finetune.py", "--data", "/root/train.jsonl",
           "--cases", "/root/cases.jsonl", "--natural", "/root/cases_natural.jsonl",
           "--spec", "/root/tools.json", "--out-dir", "/out"]
    if only is not None:
        cmd += ["--only", str(only)]
    subprocess.run(cmd, check=True)
    volume.commit()
    return json.loads(Path("/out/scorecard.json").read_text())


@app.local_entrypoint()
def main(data: str, only: int = -1):
    import json

    result = train.remote(Path(data).read_bytes(), None if only < 0 else only)
    print(json.dumps(result, indent=2))
    out = HERE / "out"
    out.mkdir(exist_ok=True)
    for entry in volume.listdir("/"):
        name = entry.path.lstrip("/")
        if name.endswith((".gguf", ".json")):
            with open(out / name, "wb") as f:
                for chunk in volume.read_file(name):
                    f.write(chunk)
            print("downloaded", name)
