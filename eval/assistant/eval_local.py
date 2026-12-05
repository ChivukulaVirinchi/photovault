"""Score a planner GGUF on this computer, the way Smriti runs it.

    python eval/assistant/eval_local.py --server path/to/llama-server --model planner.gguf \\
        --cases cases_natural2.jsonl --threads 2

Starts llama-server (JSON-schema constrained, thinking off, the app's
system prompt), asks every case once, and prints accuracy and answer times.
Standard library only; the scoring is finetune.py's.
"""

import argparse
import json
import subprocess
import time
import urllib.request
from pathlib import Path

from finetune import plan_ok

HERE = Path(__file__).parent


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--server", required=True)
    ap.add_argument("--model", required=True)
    ap.add_argument("--cases", nargs="+", default=["cases_natural2.jsonl"])
    ap.add_argument("--threads", type=int, default=2)
    ap.add_argument("--port", type=int, default=8123)
    ap.add_argument("--misses", action="store_true")
    args = ap.parse_args()
    spec = json.loads((HERE / "tools.json").read_text(encoding="utf-8"))
    server = subprocess.Popen(
        [args.server, "-m", args.model, "--jinja", "--reasoning-budget", "0", "--port", str(args.port),
         "-c", "4096", "-t", str(args.threads)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        creationflags=getattr(subprocess, "BELOW_NORMAL_PRIORITY_CLASS", 0))
    try:
        for _ in range(180):
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{args.port}/health", timeout=2)
                break
            except Exception:
                time.sleep(1)
        for name in args.cases:
            cases = [json.loads(l) for l in (HERE / name).read_text(encoding="utf-8").splitlines() if l.strip()]
            passed, times, misses = 0, [], []
            order = list(spec["plan"]["schema"]["properties"])
            for case in cases:
                messages = [{"role": "system", "content": spec["plan"]["system_prompt"]}]
                for turn in case.get("history", []):
                    plan = {k: turn["plan"][k] for k in order if k in turn["plan"]}
                    messages += [{"role": "user", "content": turn["request"]},
                                 {"role": "assistant", "content": json.dumps(plan, separators=(",", ":"))}]
                messages.append({"role": "user", "content": case["request"]})
                body = {"messages": messages,
                        "temperature": 0, "max_tokens": 96,
                        "response_format": {"type": "json_schema",
                                            "json_schema": {"name": "plan", "schema": spec["plan"]["schema"]}}}
                req = urllib.request.Request(f"http://127.0.0.1:{args.port}/v1/chat/completions",
                                             json.dumps(body).encode(), {"Content-Type": "application/json"})
                t0 = time.time()
                try:
                    with urllib.request.urlopen(req, timeout=180) as res:
                        got = json.loads(json.load(res)["choices"][0]["message"]["content"])
                except Exception:
                    got = {}
                times.append(time.time() - t0)
                if plan_ok(case["plan"], got):
                    passed += 1
                else:
                    misses.append((case["request"], case["plan"], got))
            times.sort()
            print(f"{name}: {passed}/{len(cases)} = {100 * passed / len(cases):.1f}%  "
                  f"median {times[len(times) // 2]:.2f}s  p90 {times[int(len(times) * 0.9)]:.2f}s",
                  flush=True)
            if args.misses:
                for request, want, got in misses:
                    print("   ", request, "| want", json.dumps(want), "| got", json.dumps(got))
    finally:
        server.terminate()
        server.wait()


if __name__ == "__main__":
    main()
