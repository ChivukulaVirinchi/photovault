"""Ask DeepSeek to write example titles for made-up moments.

    python tools/titles/generate.py --moments 500 --out tools/titles/data/pilot.jsonl
    python tools/titles/generate.py --moments 30000 --out tools/titles/data/full.jsonl --budget 4

Only made-up moments (facts.py) are sent. The key is read from the dsh
credentials file and never printed. Spending is added up from DeepSeek's own
usage numbers, priced at the highest current list rate, and the run stops
before `--budget` dollars.
"""

import argparse
import json
import os
import random
import re
import sys
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(__file__))
from facts import TONES, describe, moment  # noqa: E402

URL = "https://api.deepseek.com/chat/completions"
MODEL = "deepseek-flash"
# Dollars per million tokens: peak list prices, the most it can cost.
PRICE_MISS, PRICE_HIT, PRICE_OUT = 0.30, 0.03, 1.20
PER_REQUEST = 10

SYSTEM = """You write titles for photo memories in a personal photo app, the line people read above a set of their own photos.

For each moment you get the facts Smriti knows. Write exactly one title per tone:
- plain: simple and clear, like a good caption.
- warm: affectionate, human.
- playful: light, a little witty, never silly.
- wistful: looking back, gentle nostalgia.
- poetic: an image or a turn of phrase, still easy to read.

Rules:
- 2 to 8 words. Sentence case. No emojis, hashtags, quotes or exclamation marks.
- Each moment is separate: use only that moment's own facts, never another moment's.
- Use only the facts given. Never invent places, names, weather, food, activities or feelings the facts don't support. You may leave facts out; good titles pick one or two.
- Names and places exactly as given. "you" means the person looking at the app.
- Every title for a moment must be built differently; vary the opening word across moments too.
- Don't list facts ("Temple and picnic with Chen and Sam"). Pick one or two and say something about them, the way a friend would caption it.
- Good: "Sixty photos of the same sand", "Dancing while Thursday turned to gold", "Goa, finally", "Meera takes the cake", "The long way up to Shimla", "Rain on the windshield".
- Bad: "Beach and sunset in Goa", "Fun times with friends", "A wonderful day in Paris".
- Avoid stock phrases: memories, adventure, unforgettable, journey, moments, vibes, wanderlust, making memories, good times, a day to remember, through the years, snapshot.
- Don't start with the date, the weekday or the place name every time.

Answer with JSON: {"titles": [{"id": <id>, "plain": "...", "warm": "...", "playful": "...", "wistful": "...", "poetic": "..."}, ...]} in the same order as the moments."""


def api_key() -> str:
    path = os.path.expanduser("~/.dsh/.credentials.yaml")
    with open(path, encoding="utf-8") as f:
        for line in f:
            k, _, v = line.partition(":")
            if k.strip() == "DEEPSEEK_API_KEY":
                return v.strip().strip('"').strip("'")
    raise SystemExit("DEEPSEEK_API_KEY not found in ~/.dsh/.credentials.yaml")


class Meter:
    def __init__(self, budget: float):
        self.budget = budget
        self.spent = 0.0
        self.tokens = {"miss": 0, "hit": 0, "out": 0, "reasoning": 0}
        self.lock = threading.Lock()

    def add(self, usage: dict) -> None:
        hit = usage.get("prompt_cache_hit_tokens", 0)
        miss = usage.get("prompt_cache_miss_tokens", usage.get("prompt_tokens", 0) - hit)
        out = usage.get("completion_tokens", 0)
        reasoning = (usage.get("completion_tokens_details") or {}).get("reasoning_tokens", 0)
        with self.lock:
            self.tokens["miss"] += miss
            self.tokens["hit"] += hit
            self.tokens["out"] += out
            self.tokens["reasoning"] += reasoning
            self.spent += (miss * PRICE_MISS + hit * PRICE_HIT + out * PRICE_OUT) / 1e6

    def over(self) -> bool:
        with self.lock:
            return self.spent >= self.budget


def ask(key: str, batch: list, meter: Meter) -> list:
    user = "\n".join(f"{i}. {describe(m)}" for i, m in batch)
    body = json.dumps({
        "model": MODEL,
        "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": user}],
        "response_format": {"type": "json_object"},
        "temperature": 1.3,
        "max_tokens": 4000,
        "thinking": {"type": "disabled"},
    }).encode()
    for attempt in range(4):
        req = urllib.request.Request(URL, data=body, headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {key}",
        })
        try:
            with urllib.request.urlopen(req, timeout=180) as r:
                data = json.load(r)
            meter.add(data.get("usage", {}))
            text = data["choices"][0]["message"]["content"]
            titles = json.loads(text).get("titles", [])
            return titles if isinstance(titles, list) else []
        except urllib.error.HTTPError as e:
            msg = e.read().decode(errors="replace")[:300]
            if e.code in (400, 401, 402, 403):
                raise SystemExit(f"DeepSeek refused ({e.code}): {msg}")
            time.sleep(2 ** attempt)
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError, KeyError):
            time.sleep(2 ** attempt)
    return []


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--moments", type=int, default=500)
    ap.add_argument("--out", required=True)
    ap.add_argument("--budget", type=float, default=0.5)
    ap.add_argument("--workers", type=int, default=16)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--append", action="store_true")
    args = ap.parse_args()

    rng = random.Random(args.seed)
    moments = [moment(rng) for _ in range(args.moments)]
    batches = [list(enumerate(moments))[i:i + PER_REQUEST] for i in range(0, len(moments), PER_REQUEST)]
    key = api_key()
    meter = Meter(args.budget)
    os.makedirs(os.path.dirname(args.out) or ".", exist_ok=True)
    out = open(args.out, "a" if args.append else "w", encoding="utf-8")
    write = threading.Lock()
    done = [0, 0]

    def run(batch):
        if meter.over():
            return
        by_id = dict(batch)
        for t in ask(key, batch, meter):
            if not isinstance(t, dict):
                continue
            m = by_id.get(t.get("id"))
            if m is None:
                continue
            titles = {tone: t.get(tone, "") for tone in TONES if isinstance(t.get(tone), str)}
            with write:
                out.write(json.dumps({"moment": m, "titles": titles}, ensure_ascii=False) + "\n")
                done[0] += 1
        with write:
            done[1] += 1
            if done[1] % 10 == 0 or done[1] == len(batches):
                print(f"{done[1]}/{len(batches)} requests, {done[0]} moments, "
                      f"${meter.spent:.3f} (max rate), tokens {meter.tokens}", flush=True)

    start = time.time()
    with ThreadPoolExecutor(args.workers) as pool:
        list(pool.map(run, batches))
    out.close()
    print(f"done in {time.time() - start:.0f}s: {done[0]} moments, ${meter.spent:.3f} at most, "
          f"tokens {meter.tokens}")


if __name__ == "__main__":
    main()
