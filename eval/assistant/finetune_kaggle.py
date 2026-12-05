"""Run finetune.py on Kaggle's free GPU and download the winner.

    python eval/assistant/finetune_kaggle.py --data train.jsonl --out-dir models/ --user NAME

Uploads the training data, the test set and the planner spec as a private
dataset, pushes finetune.py as a private GPU notebook (it trains and tests
every candidate there), waits, and fetches the best model and the scorecard
comparing them all. Uses the Kaggle CLI's saved login.
"""

import argparse
import json
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).parent
DATASET = "smriti-planner-data"
# Each run gets its own notebook: reusing a name, even after deleting it,
# can run stale code or sit queued behind the old one.
KERNEL = f"smriti-planner-{int(time.time())}"


def kaggle(*args, check=True):
    result = subprocess.run(["kaggle", *args], capture_output=True, text=True, encoding="utf-8")
    if check and result.returncode != 0:
        raise SystemExit(f"kaggle {' '.join(args)} failed:\n{result.stdout}{result.stderr}")
    return result.stdout + result.stderr


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True)
    ap.add_argument("--out-dir", required=True)
    ap.add_argument("--user", required=True, help="Kaggle username")
    # T4 is the free GPU. Asking for an L4 without access to one gets a
    # CPU-only machine that starts at once and trains at minutes per step.
    ap.add_argument("--gpu", default="NvidiaTeslaT4")
    ap.add_argument("--only", type=int, default=None,
                    help="train and test just this candidate (see CANDIDATES in finetune.py)")
    ap.add_argument("--no-baseline", action="store_true",
                    help="skip scoring the untrained bases (already measured)")
    args = ap.parse_args()

    with tempfile.TemporaryDirectory() as tmp:
        data_dir = Path(tmp, "data")
        data_dir.mkdir()
        shutil.copy(args.data, data_dir / "train.jsonl")
        shutil.copy(HERE / "cases.jsonl", data_dir / "cases.jsonl")
        shutil.copy(HERE / "cases_natural.jsonl", data_dir / "cases_natural.jsonl")
        shutil.copy(HERE / "cases_natural2.jsonl", data_dir / "cases_natural2.jsonl")
        shutil.copy(HERE / "cases_followup.jsonl", data_dir / "cases_followup.jsonl")
        shutil.copy(HERE / "tools.json", data_dir / "tools.json")
        (data_dir / "dataset-metadata.json").write_text(json.dumps({
            "title": "Smriti planner data", "id": f"{args.user}/{DATASET}",
            "licenses": [{"name": "CC0-1.0"}]}))
        created = kaggle("datasets", "create", "-p", str(data_dir), check=False)
        if "already" in created.lower() or "409" in created:
            kaggle("datasets", "version", "-p", str(data_dir), "-m", "new data", "--dir-mode", "skip")
        elif "error" in created.lower() and "successful" not in created.lower():
            raise SystemExit(f"dataset upload failed:\n{created}")
        for _ in range(60):  # a new version must be ready before the notebook mounts it
            if "ready" in kaggle("datasets", "status", f"{args.user}/{DATASET}", check=False):
                break
            time.sleep(5)

        code_dir = Path(tmp, "code")
        code_dir.mkdir()
        code = (HERE / "finetune.py").read_text(encoding="utf-8")
        if args.only is not None:
            # A notebook takes no arguments; pass them in the code itself.
            code = f"import sys\nsys.argv += ['--only', '{args.only}']\n" + code
        if args.no_baseline:
            code = "import sys\nsys.argv += ['--no-baseline']\n" + code
        (code_dir / "finetune.py").write_text(code, encoding="utf-8")
        (code_dir / "kernel-metadata.json").write_text(json.dumps({
            "id": f"{args.user}/{KERNEL}", "title": KERNEL,
            "code_file": "finetune.py", "language": "python", "kernel_type": "script",
            "is_private": True, "enable_gpu": True, "enable_internet": True,
            "machine_shape": args.gpu, "dataset_sources": [f"{args.user}/{DATASET}"]}))
        print(kaggle("kernels", "push", "-p", str(code_dir), "--accelerator", args.gpu))

    started = time.time()
    while True:
        time.sleep(60)
        status = kaggle("kernels", "status", f"{args.user}/{KERNEL}", check=False)
        print(f"{(time.time() - started) / 60:.0f} min: {status.strip().splitlines()[-1]}", flush=True)
        if any(s in status.lower() for s in ("complete", "error", "cancel")):
            break

    out = Path(args.out_dir)
    out.mkdir(parents=True, exist_ok=True)
    kaggle("kernels", "output", f"{args.user}/{KERNEL}", "-p", str(out), check=False)
    kaggle("kernels", "delete", f"{args.user}/{KERNEL}", "-y", check=False)
    results = sorted(out.glob("candidate-*.json"))
    if not results:
        raise SystemExit(f"no model came back; see the notebook log in {out}")
    for result in results:
        print(result.read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()
