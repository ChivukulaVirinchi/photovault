"""Train Smriti's title writer (runs as a Kaggle notebook on a GPU).

Input: the moment's facts as tokens. Output: the title one character at a
time, with {PLACE}, {COUNTRY}, {PERSON_n} as single tokens. A small
encoder-decoder transformer (~7M parameters) exported to ONNX: given the
facts and the title so far, the next character's scores.

Writes /kaggle/working/titles.onnx and /kaggle/working/titles_vocab.json.
"""

import glob
import json
import math
import os
import random
import re
import time

import torch
import torch.nn as nn

torch.manual_seed(0)
random.seed(0)
dev = "cuda" if torch.cuda.is_available() else "cpu"
OUT = "/kaggle/working" if os.path.isdir("/kaggle/working") else "."

path = (glob.glob("/kaggle/input/**/pairs.jsonl", recursive=True) or ["data/train/pairs.jsonl"])[0]
pairs = [json.loads(l) for l in open(path, encoding="utf-8")]
print(len(pairs), "pairs from", path)

# ---------- vocabularies ----------
SLOTS = ["{PLACE}", "{COUNTRY}"] + [f"{{PERSON_{i}}}" for i in range(1, 5)]
PAD, BOS, EOS, UNK = "<pad>", "<s>", "</s>", "<unk>"
SLOT_RE = re.compile("|".join(re.escape(s) for s in SLOTS))


def src_tokens(src: str) -> list:
    out = []
    for part in src.split(" | "):
        key, eq, value = part.partition("=")
        if not eq:
            out.append(key)
            continue
        if key in ("people", "things"):
            out.append(key)
            out += [f"{key}:{v}" for v in value.split(",")]
        else:
            out.append(f"{key}:{value}")
    return out


def tgt_tokens(tgt: str) -> list:
    out, i = [], 0
    for m in SLOT_RE.finditer(tgt):
        out += list(tgt[i:m.start()])
        out.append(m.group())
        i = m.end()
    out += list(tgt[i:])
    return out


src_counts, tgt_counts = {}, {}
for p in pairs:
    for t in src_tokens(p["src"]):
        src_counts[t] = src_counts.get(t, 0) + 1
    for t in tgt_tokens(p["tgt"]):
        tgt_counts[t] = tgt_counts.get(t, 0) + 1
src_vocab = [PAD, UNK] + sorted(t for t, n in src_counts.items() if n >= 2)
tgt_vocab = [PAD, BOS, EOS, UNK] + SLOTS + sorted(t for t, n in tgt_counts.items() if n >= 3 and t not in SLOTS)
si = {t: i for i, t in enumerate(src_vocab)}
ti = {t: i for i, t in enumerate(tgt_vocab)}
print(len(src_vocab), "fact tokens,", len(tgt_vocab), "title tokens")

MAX_SRC, MAX_TGT = 48, 72


def encode(p):
    s = [si.get(t, 1) for t in src_tokens(p["src"])][:MAX_SRC]
    t = [1] + [ti.get(c, 3) for c in tgt_tokens(p["tgt"])][: MAX_TGT - 2] + [2]
    return s, t


data = [encode(p) for p in pairs]
split = max(500, len(data) // 50)
val, train = data[:split], data[split:]


def batches(items, size, shuffle):
    idx = list(range(len(items)))
    if shuffle:
        random.shuffle(idx)
    for b in range(0, len(idx), size):
        chunk = [items[i] for i in idx[b:b + size]]
        S = max(len(s) for s, _ in chunk)
        T = max(len(t) for _, t in chunk)
        src = torch.zeros(len(chunk), S, dtype=torch.long)
        tgt = torch.zeros(len(chunk), T, dtype=torch.long)
        for i, (s, t) in enumerate(chunk):
            src[i, :len(s)] = torch.tensor(s)
            tgt[i, :len(t)] = torch.tensor(t)
        yield src.to(dev), tgt.to(dev)


# ---------- model ----------
D, HEADS, ENC, DEC, FF = 256, 4, 3, 4, 1024


class Attention(nn.Module):
    """Multi-head attention written out, so ONNX keeps every length dynamic."""

    def __init__(self):
        super().__init__()
        self.q, self.k, self.v, self.o = (nn.Linear(D, D) for _ in range(4))

    def forward(self, x, mem, bias):
        b = x.shape[0]
        q = self.q(x).view(b, -1, HEADS, D // HEADS).transpose(1, 2)
        k = self.k(mem).view(b, -1, HEADS, D // HEADS).transpose(1, 2)
        v = self.v(mem).view(b, -1, HEADS, D // HEADS).transpose(1, 2)
        att = (q @ k.transpose(-1, -2)) / math.sqrt(D // HEADS) + bias
        h = (att.softmax(-1) @ v).transpose(1, 2).reshape(b, -1, D)
        return self.o(h)


class Block(nn.Module):
    def __init__(self, cross: bool):
        super().__init__()
        self.n1, self.n2, self.n3 = nn.LayerNorm(D), nn.LayerNorm(D), nn.LayerNorm(D)
        self.self_att = Attention()
        self.cross = Attention() if cross else None
        self.ff = nn.Sequential(nn.Linear(D, FF), nn.GELU(), nn.Linear(FF, D))
        self.drop = nn.Dropout(0.1)

    def forward(self, x, self_bias, mem=None, mem_bias=None):
        h = self.n1(x)
        x = x + self.drop(self.self_att(h, h, self_bias))
        if self.cross is not None:
            x = x + self.drop(self.cross(self.n2(x), mem, mem_bias))
        return x + self.drop(self.ff(self.n3(x)))


class TitleWriter(nn.Module):
    def __init__(self):
        super().__init__()
        self.src_emb = nn.Embedding(len(src_vocab), D, padding_idx=0)
        self.tgt_emb = nn.Embedding(len(tgt_vocab), D, padding_idx=0)
        self.pos = nn.Embedding(MAX_TGT, D)
        self.enc = nn.ModuleList(Block(False) for _ in range(ENC))
        self.dec = nn.ModuleList(Block(True) for _ in range(DEC))
        self.enc_norm, self.dec_norm = nn.LayerNorm(D), nn.LayerNorm(D)
        self.out = nn.Linear(D, len(tgt_vocab))

    def forward(self, src, tgt):
        # Facts are a set: no positions on the encoder side.
        pad = (src == 0).float()[:, None, None, :] * -1e9
        s = self.src_emb(src) * math.sqrt(D)
        for block in self.enc:
            s = block(s, pad)
        s = self.enc_norm(s)
        n = tgt.shape[1]
        steps = torch.arange(n, device=tgt.device)
        causal = (steps[None, :] > steps[:, None]).float()[None, None] * -1e9
        t = self.tgt_emb(tgt) * math.sqrt(D) + self.pos(steps)[None]
        for block in self.dec:
            t = block(t, causal, s, pad)
        return self.out(self.dec_norm(t))


model = TitleWriter().to(dev)
print(sum(p.numel() for p in model.parameters()) / 1e6, "M parameters")

EPOCHS = int(os.environ.get("EPOCHS", "30"))
opt = torch.optim.AdamW(model.parameters(), lr=6e-4, weight_decay=0.05)
steps = EPOCHS * math.ceil(len(train) / 128)
sched = torch.optim.lr_scheduler.OneCycleLR(opt, 6e-4, total_steps=steps, pct_start=0.06)
loss_fn = nn.CrossEntropyLoss(ignore_index=0, label_smoothing=0.05)

best, start = 1e9, time.time()
for epoch in range(EPOCHS):
    model.train()
    for src, tgt in batches(train, 128, True):
        logits = model(src, tgt[:, :-1])
        loss = loss_fn(logits.reshape(-1, logits.shape[-1]), tgt[:, 1:].reshape(-1))
        opt.zero_grad()
        loss.backward()
        nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        opt.step()
        sched.step()
    model.eval()
    with torch.no_grad():
        total, n = 0.0, 0
        for src, tgt in batches(val, 256, False):
            logits = model(src, tgt[:, :-1])
            total += loss_fn(logits.reshape(-1, logits.shape[-1]), tgt[:, 1:].reshape(-1)).item()
            n += 1
    v = total / n
    print(f"epoch {epoch + 1}: val {v:.3f} ({time.time() - start:.0f}s)", flush=True)
    if v < best:
        best = v
        torch.save(model.state_dict(), f"{OUT}/best.pt")

model.load_state_dict(torch.load(f"{OUT}/best.pt"))
model.eval()


def sample(src_text, temperature=0.9, top_p=0.92):
    s = torch.tensor([[si.get(t, 1) for t in src_tokens(src_text)]], device=dev)
    out = [1]
    with torch.no_grad():
        for _ in range(MAX_TGT - 1):
            logits = model(s, torch.tensor([out], device=dev))[0, -1] / temperature
            logits[[0, 1, 3]] = float("-inf")  # never padding, start or unknown
            probs = torch.softmax(logits, -1)
            sorted_p, order = probs.sort(descending=True)
            keep = (sorted_p.cumsum(0) - sorted_p) < top_p
            choice = order[keep][torch.multinomial(sorted_p[keep] / sorted_p[keep].sum(), 1)].item()
            if choice == 2:
                break
            out.append(choice)
    return "".join(tgt_vocab[i] for i in out[1:])


for p in random.sample(pairs[:split], 12):
    print(p["src"])
    print("   ", [sample(p["src"]) for _ in range(3)])

# ---------- export ----------
model.cpu()


class Export(nn.Module):
    def __init__(self, m):
        super().__init__()
        self.m = m

    def forward(self, src, tgt):
        return self.m(src, tgt)[:, -1]


torch.onnx.export(
    Export(model).eval(),
    (torch.ones(1, 12, dtype=torch.long), torch.ones(1, 5, dtype=torch.long)),
    f"{OUT}/titles.onnx",
    input_names=["src", "tgt"],
    output_names=["logits"],
    dynamic_axes={"src": {0: "b", 1: "s"}, "tgt": {0: "b", 1: "t"}, "logits": {0: "b"}},
    opset_version=17,
    dynamo=False,
)
json.dump({"src": src_vocab, "tgt": tgt_vocab, "max_src": MAX_SRC, "max_tgt": MAX_TGT},
          open(f"{OUT}/titles_vocab.json", "w", encoding="utf-8"), ensure_ascii=False)
print("exported", os.path.getsize(f"{OUT}/titles.onnx") / 1e6, "MB")
