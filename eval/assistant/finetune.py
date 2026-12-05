"""Train the on-device Assistant's planner, test every version, keep the best.

Runs on a GPU machine (finetune_kaggle.py runs it on Kaggle's free one):
for each base model and setting, train a LoRA adapter on the plan answers
and merge it in, convert to GGUF, then run the test set (cases.jsonl, never
trained on) with llama.cpp on the CPU alone, the way Smriti runs it. The
most accurate version that answers fast enough is written out with a table
comparing them all.

    python finetune.py --data train.jsonl --cases cases.jsonl --spec tools.json --out-dir out/

Training is on the answers only, in the chat format llama-server uses with
thinking off, so what it learns is what runs.
"""

import argparse
import json
import os
import subprocess
import sys
import time
import urllib.request

# One GPU: SFTTrainer refuses to run on several from one process (Kaggle's
# T4 machine has two), and one is plenty for these model sizes.
os.environ.setdefault("CUDA_VISIBLE_DEVICES", "0")

def kaggle_input(name):
    """Where Kaggle mounted a file of the uploaded dataset (the layout varies)."""
    import glob
    found = glob.glob(f"/kaggle/input/**/{name}", recursive=True)
    return found[0] if found else None
LLAMA = "/tmp/llama.cpp"

# Base models and training settings to try, smallest first.
# One pass is plenty: on the first run the loss had flattened a third of
# the way through it.
CANDIDATES = [
    {"base": "Qwen/Qwen3-0.6B", "epochs": 1, "lr": 2e-4},
    {"base": "Qwen/Qwen3.5-0.8B", "epochs": 1, "lr": 2e-4},
    {"base": "Qwen/Qwen3.5-2B", "epochs": 1, "lr": 1e-4},
]
# A step slower than this means a missing GPU kernel, not a big model; stop
# rather than burn the session.
MAX_STEP_SECONDS = 30
# Slowest acceptable answer on a CPU, in seconds (median over the test set).
MAX_SECONDS = 1.5


def sh(*cmd, **kw):
    print("$", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True, **kw)


def gpu_report(when):
    """What the GPU looks like to the machine and to PyTorch."""
    try:
        subprocess.run(["nvidia-smi", "--query-gpu=name,driver_version,memory.total", "--format=csv"])
    except FileNotFoundError:
        print("no nvidia-smi: this machine has no GPU attached", flush=True)
    subprocess.run([sys.executable, "-c", "import torch; print('torch', torch.__version__, "
                    "'cuda', torch.version.cuda, 'available', torch.cuda.is_available())"])
    print(f"(gpu report {when})", flush=True)


def setup():
    gpu_report("before installs")
    # Keep the image's PyTorch: a newer one from PyPI can be built for a newer
    # CUDA than the machine's driver, which leaves the GPU invisible and
    # training silently on the CPU.
    torch_version = subprocess.run(
        [sys.executable, "-c", "import torch; print(torch.__version__)"],
        capture_output=True, text=True, check=True).stdout.strip()
    with open("/tmp/constraints.txt", "w") as f:
        f.write(f"torch=={torch_version}\n")
    pin = ["-c", "/tmp/constraints.txt"]
    # The versions tested with --dry-run. Kaggle's image ships an old torchao
    # that these refuse to load next to; training doesn't use it.
    subprocess.run([sys.executable, "-m", "pip", "uninstall", "-y", "-q", "torchao"])
    sh(sys.executable, "-m", "pip", "install", "-q", *pin, "transformers==5.23.0", "trl==1.18.1",
       "peft==0.21.3", "datasets", "accelerate", "gguf")
    # Qwen3.5's linear-attention layers are many times slower without these
    # GPU kernels; pure Triton, nothing to compile.
    # Its Triton kernels need more shared memory than a T4 has (they crash
    # mid-backward there), so it's for Ampere and newer only; the standard
    # PyTorch path trains fine, just slower.
    capability = subprocess.run(
        [sys.executable, "-c", "import torch; print(torch.cuda.get_device_capability()[0] "
         "if torch.cuda.is_available() else 0)"], capture_output=True, text=True).stdout.strip()
    if capability.isdigit() and int(capability) >= 8:
        subprocess.run([sys.executable, "-m", "pip", "install", "-q", *pin, "flash-linear-attention"])
    else:
        subprocess.run([sys.executable, "-m", "pip", "uninstall", "-y", "-q", "flash-linear-attention", "fla-core"])
    gpu_report("after installs")
    import torch
    if not torch.cuda.is_available():
        raise SystemExit("no GPU visible to PyTorch; not training on the CPU")
    if not os.path.exists(f"{LLAMA}/build/bin/llama-server"):
        sh("git", "clone", "--depth", "1", "https://github.com/ggml-org/llama.cpp", LLAMA)
        # CPU-only build: speed is measured the way Smriti runs.
        sh("cmake", "-S", LLAMA, "-B", f"{LLAMA}/build", "-DGGML_CUDA=OFF", "-DLLAMA_CURL=OFF",
           "-DCMAKE_BUILD_TYPE=Release")
        sh("cmake", "--build", f"{LLAMA}/build", "-j", "--target", "llama-server", "llama-quantize")


def train(cand, rows, workdir, dry_run=False):
    import torch
    from transformers import TrainerCallback

    class Pace(TrainerCallback):
        """Prints progress, and gives up when steps are far too slow."""

        def on_step_end(self, args, state, control, **kwargs):
            now = time.time()
            took = now - getattr(self, "last", now)
            self.last = now
            if state.global_step % 10 == 0:
                print(f"step {state.global_step}/{state.max_steps} ({took:.1f}s/step)", flush=True)
            if state.global_step > 3 and took > MAX_STEP_SECONDS and not dry_run:
                raise RuntimeError(f"{took:.0f}s per step is too slow; giving up on {cand['base']}")

    from datasets import Dataset
    from peft import LoraConfig
    from transformers import AutoModelForCausalLM, AutoModelForImageTextToText, AutoTokenizer
    from trl import SFTConfig, SFTTrainer

    gpu = torch.cuda.is_available()
    # Real bf16 needs compute capability 8.0 (Ampere) or newer. PyTorch says
    # a T4 "supports" it by emulation, which trains slowly and sends TRL's
    # loss kernel down a path the T4 can't run: use fp16 there instead.
    bf16 = gpu and torch.cuda.get_device_capability()[0] >= 8
    if gpu and not bf16:
        import trl.kernels.chunked_logprob as chunked
        chunked._MM_OUT_DTYPE = False
    tokenizer = AutoTokenizer.from_pretrained(cand["base"])

    def render(row):
        # Everything before the last answer is the prompt (one earlier
        # exchange for follow-ups); only that answer is learned.
        prompt = tokenizer.apply_chat_template(row["messages"][:-1], tokenize=False,
                                               add_generation_prompt=True, enable_thinking=False)
        return {"prompt": prompt, "completion": row["messages"][-1]["content"] + tokenizer.eos_token}

    dataset = Dataset.from_list([render(r) for r in rows]).shuffle(seed=0)
    batch, accumulate = 16, 2
    steps = max(1, int(len(dataset) * cand["epochs"] / (batch * accumulate)))
    dtype = torch.bfloat16 if bf16 else torch.float32  # T4/P100 have no bf16
    try:
        model = AutoModelForCausalLM.from_pretrained(cand["base"], dtype=dtype)
    except ValueError:
        # Qwen3.5 checkpoints are image-and-text models; the text part is tuned.
        model = AutoModelForImageTextToText.from_pretrained(cand["base"], dtype=dtype)

    trainer = SFTTrainer(
        callbacks=[Pace()],
        model=model,
        processing_class=tokenizer,
        train_dataset=dataset,
        peft_config=LoraConfig(r=32, lora_alpha=64, lora_dropout=0.05,
                               target_modules="all-linear", task_type="CAUSAL_LM"),
        args=SFTConfig(output_dir=f"{workdir}/run", num_train_epochs=cand["epochs"],
                       learning_rate=cand["lr"], lr_scheduler_type="cosine",
                       warmup_steps=max(1, steps // 20), max_steps=2 if dry_run else -1,
                       per_device_train_batch_size=batch, gradient_accumulation_steps=accumulate,
                       bf16=bf16, fp16=gpu and not bf16, max_length=512, completion_only_loss=True,
                       logging_steps=20, save_strategy="no", report_to=[]),
    )
    trainer.train()
    trainer.model.merge_and_unload().save_pretrained(f"{workdir}/model")
    tokenizer.save_pretrained(f"{workdir}/model")
    del trainer, model
    if gpu:
        torch.cuda.empty_cache()
    if dry_run:
        return None
    return to_gguf(workdir)


def untrained(cand, workdir):
    """The base model as it comes, converted the same way, for comparison."""
    from huggingface_hub import snapshot_download
    path = snapshot_download(cand["base"])
    sh("rm", "-rf", f"{workdir}/model")
    sh("mkdir", "-p", workdir)
    # The cache's snapshot files are links into its blob store: copy what
    # they point at.
    sh("cp", "-rL", path, f"{workdir}/model")
    return to_gguf(workdir)


def to_gguf(workdir):
    f16 = f"{workdir}/model-f16.gguf"
    sh(sys.executable, f"{LLAMA}/convert_hf_to_gguf.py", f"{workdir}/model", "--outtype", "f16",
       "--outfile", f16)
    q4 = f"{workdir}/model-q4_k_m.gguf"
    sh(f"{LLAMA}/build/bin/llama-quantize", f16, q4, "Q4_K_M")
    return q4


def norm(text):
    return " ".join(str(text or "").lower().split())


def plan_ok(want, got):
    if got.get("do") != want["do"]:
        return False
    if {norm(p) for p in got.get("people", [])} != {norm(p) for p in want.get("people", [])}:
        return False
    if any(norm(got.get(k)) != norm(want.get(k)) for k in ("place", "when", "media", "junk")):
        return False
    if want.get("what") and norm(want["what"]).split()[-1] not in norm(got.get("what")):
        return False
    return not want.get("title") or norm(want["title"]) == norm(got.get("title"))


def test(gguf, cases, spec, port=8099):
    """Accuracy and CPU speed on the test set."""
    server = subprocess.Popen([f"{LLAMA}/build/bin/llama-server", "-m", gguf, "--jinja",
                               "--reasoning-budget", "0", "--port", str(port), "-c", "4096",
                               "-t", str(os.cpu_count() or 4)],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(120):
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2)
                break
            except Exception:
                time.sleep(1)
        passed, times, misses = 0, [], []
        order = list(spec["plan"]["schema"]["properties"])
        for case in cases:
            messages = [{"role": "system", "content": spec["plan"]["system_prompt"]}]
            for turn in case.get("history", []):  # follow-ups: the earlier exchange, as the app sends it
                plan = {k: turn["plan"][k] for k in order if k in turn["plan"]}
                messages += [{"role": "user", "content": turn["request"]},
                             {"role": "assistant", "content": json.dumps(plan, separators=(",", ":"))}]
            messages.append({"role": "user", "content": case["request"]})
            body = {"messages": messages,
                    "temperature": 0, "max_tokens": 96,
                    "response_format": {"type": "json_schema",
                                        "json_schema": {"name": "plan", "schema": spec["plan"]["schema"]}}}
            req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/chat/completions",
                                         json.dumps(body).encode(), {"Content-Type": "application/json"})
            t0 = time.time()
            try:
                with urllib.request.urlopen(req, timeout=120) as res:
                    got = json.loads(json.load(res)["choices"][0]["message"]["content"])
            except Exception:
                got = {}
            times.append(time.time() - t0)
            if plan_ok(case["plan"], got):
                passed += 1
            elif len(misses) < 15:
                misses.append({"request": case["request"], "want": case["plan"], "got": got})
        times.sort()
        return {"accuracy": passed / len(cases), "median_s": times[len(times) // 2],
                "p90_s": times[int(len(times) * 0.9)], "misses": misses}
    finally:
        server.terminate()
        server.wait()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", default=kaggle_input("train.jsonl"))
    ap.add_argument("--cases", default=kaggle_input("cases.jsonl"))
    ap.add_argument("--spec", default=kaggle_input("tools.json"))
    ap.add_argument("--natural", default=kaggle_input("cases_natural.jsonl"),
                    help="hand-written requests in natural words, also never trained on")
    ap.add_argument("--followup", default=kaggle_input("cases_followup.jsonl"),
                    help="two-turn conversations, written before any follow-up training data")
    ap.add_argument("--natural2", default=kaggle_input("cases_natural2.jsonl"),
                    help="a third set, written before the training data it is scored against")
    ap.add_argument("--no-baseline", action="store_true", help="skip scoring the untrained bases")
    ap.add_argument("--out-dir", default="/kaggle/working")
    ap.add_argument("--only", type=int, default=None, help="train just this candidate")
    ap.add_argument("--dry-run", action="store_true",
                    help="two training steps on a tiny model, to check the code before a real run")
    args = ap.parse_args()

    if args.dry_run:
        with open(args.data, encoding="utf-8") as f:
            rows = [json.loads(line) for line, _ in zip(f, range(64))]
        tiny = {"base": "trl-internal-testing/tiny-Qwen3ForCausalLM", "epochs": 1, "lr": 1e-4}
        train(tiny, rows, "dry-run", dry_run=True)
        print("dry run ok")
        return
    setup()
    with open(args.data, encoding="utf-8") as f:
        rows = [json.loads(line) for line in f if line.strip()]
    with open(args.cases, encoding="utf-8") as f:
        cases = [json.loads(line) for line in f if line.strip()]
    with open(args.spec, encoding="utf-8") as f:
        spec = json.load(f)
    natural = []
    if args.natural:
        with open(args.natural, encoding="utf-8") as f:
            natural = [json.loads(line) for line in f if line.strip()]

    followup = []
    if args.followup:
        with open(args.followup, encoding="utf-8") as f:
            followup = [json.loads(line) for line in f if line.strip()]
    natural2 = []
    if args.natural2:
        with open(args.natural2, encoding="utf-8") as f:
            natural2 = [json.loads(line) for line in f if line.strip()]

    def score_both(gguf):
        score = test(gguf, cases, spec)
        accs = [score["accuracy"]]
        for key, extra, port in (("natural", natural, 8098), ("natural2", natural2, 8097),
                                 ("followup", followup, 8096)):
            if extra:
                got = test(gguf, extra, spec, port=port)
                score[f"{key}_accuracy"] = got["accuracy"]
                score[f"{key}_misses"] = got["misses"]
                accs.append(got["accuracy"])
        score["overall"] = sum(accs) / len(accs)
        return score

    candidates = [CANDIDATES[args.only]] if args.only is not None else CANDIDATES
    results = []
    for i, cand in enumerate(candidates):
        workdir = f"/tmp/cand{i}"
        n = args.only if args.only is not None else i
        if not args.no_baseline:
            try:
                base_score = score_both(untrained(cand, f"/tmp/base{i}"))
                os.makedirs(args.out_dir, exist_ok=True)
                with open(f"{args.out_dir}/baseline-{n}.json", "w") as f:
                    json.dump({**cand, **base_score}, f, indent=2)
                print("untrained", json.dumps({k: v for k, v in base_score.items()
                                               if "misses" not in k}), flush=True)
            except Exception:
                import traceback
                print(f"baseline {cand['base']} failed:\n{traceback.format_exc()}", flush=True)
        try:
            gguf = train(cand, rows, workdir)
            score = score_both(gguf)
        except Exception:  # one failed candidate shouldn't sink the rest
            import traceback
            print(f"candidate {cand} failed:\n{traceback.format_exc()}", flush=True)
            continue
        results.append({**cand, **score, "gguf": gguf})
        print(json.dumps({k: v for k, v in results[-1].items() if "misses" not in k}), flush=True)
        # Saved as each one finishes, so a run cut short still returns them.
        os.makedirs(args.out_dir, exist_ok=True)
        sh("cp", gguf, f"{args.out_dir}/candidate-{n}.gguf")
        with open(f"{args.out_dir}/candidate-{n}.json", "w") as f:
            json.dump({k: v for k, v in results[-1].items() if k != "gguf"}, f, indent=2)

    if not results:
        raise SystemExit("every candidate failed")
    fast = [r for r in results if r["median_s"] <= MAX_SECONDS] or results
    best = max(fast, key=lambda r: (r["overall"], -r["median_s"]))
    os.makedirs(args.out_dir, exist_ok=True)
    sh("cp", best["gguf"], f"{args.out_dir}/planner-q4_k_m.gguf")
    with open(f"{args.out_dir}/scorecard.json", "w") as f:
        json.dump({"best": {k: v for k, v in best.items() if k != "gguf"},
                   "all": [{k: v for k, v in r.items() if k != "gguf" and "misses" not in k}
                           for r in results]},
                  f, indent=2)
    print("best:", json.dumps({k: v for k, v in best.items() if k != "gguf" and "misses" not in k}))


if __name__ == "__main__":
    main()
