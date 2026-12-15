"""Shrink the trained title writer and put it in the app.

    python tools/titles/install.py data/kaggle-out

Quantizes `titles.onnx` to 8-bit weights, copies it with its vocabulary to
`src/services/title_model/`, and writes a few titles for made-up moments as a check.
"""

import json
import os
import random
import shutil
import sys

import numpy as np
import onnxruntime as ort
from onnxruntime.quantization import QuantType, quantize_dynamic

sys.path.insert(0, os.path.dirname(__file__))
from facts import moment, serialize  # noqa: E402

src_dir = sys.argv[1]
root = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
dest = os.path.join(root, "src", "services", "title_model")
os.makedirs(dest, exist_ok=True)
model = os.path.join(dest, "titles.onnx")
quantize_dynamic(os.path.join(src_dir, "titles.onnx"), model, weight_type=QuantType.QInt8)
shutil.copy(os.path.join(src_dir, "titles_vocab.json"), os.path.join(dest, "titles_vocab.json"))
# Every word the model learned from: the app drops drafts with any other
# (the model writes a letter at a time and can misspell).
import collections, re  # noqa: E402
counts = collections.Counter()
pairs = os.path.join(os.path.dirname(__file__), "data", "train", "pairs.jsonl")
for line in open(pairs, encoding="utf-8"):
    for w in re.findall(r"[a-z']+", json.loads(line)["tgt"].lower()):
        counts[w.strip("'")] += 1
vocab_path = os.path.join(dest, "titles_vocab.json")
v = json.load(open(vocab_path, encoding="utf-8"))
v["words"] = sorted(w for w, n in counts.items() if n >= 3 and w)
json.dump(v, open(vocab_path, "w", encoding="utf-8"), ensure_ascii=False)
print(f"installed {os.path.getsize(model) / 1e6:.1f} MB in {dest}")

vocab = json.load(open(os.path.join(dest, "titles_vocab.json"), encoding="utf-8"))
si = {t: i for i, t in enumerate(vocab["src"])}
tgt = vocab["tgt"]
sess = ort.InferenceSession(model)


def tokens(src):
    out = []
    for part in src.split(" | "):
        key, eq, value = part.partition("=")
        if not eq:
            out.append(key)
        elif key in ("people", "things"):
            out.append(key)
            out += [f"{key}:{v}" for v in value.split(",") if v]
        else:
            out.append(f"{key}:{value}")
    return [si.get(t, 1) for t in out]


def write(src, rng, n=4):
    s = np.array([tokens(src)] * n, np.int64)
    seqs = [[1] for _ in range(n)]
    done = [False] * n
    for _ in range(vocab["max_tgt"] - 1):
        logits = sess.run(None, {"src": s, "tgt": np.array(seqs, np.int64)})[0] / 0.8
        logits[:, [0, 1, 3]] = -1e9
        for i in range(n):
            if done[i]:
                seqs[i].append(0)
                continue
            p = np.exp(logits[i] - logits[i].max())
            p /= p.sum()
            order = np.argsort(-p)
            keep = order[: max(1, int(np.searchsorted(np.cumsum(p[order]), 0.92)) + 1)]
            c = int(rng.choice(keep, p=p[keep] / p[keep].sum()))
            if c == 2:
                done[i] = True
                c = 0
            seqs[i].append(c)
        if all(done):
            break
    return ["".join(tgt[c] for c in q[1:] if c) for q in seqs]


rng = np.random.default_rng(3)
r = random.Random(42)
for _ in range(10):
    m = moment(r)
    src = serialize(m, r.choice(["plain", "warm", "playful", "wistful", "poetic"]))
    print(src)
    print("   ", write(src, rng))
