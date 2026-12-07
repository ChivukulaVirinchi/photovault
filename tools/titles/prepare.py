"""Turn DeepSeek's examples into training pairs.

    python tools/titles/prepare.py data/full.jsonl data/pilot3.jsonl --out data/train

Writes `pairs.jsonl` ({"src": serialized facts, "tgt": slotted title}) with
only titles true to their moment (check.py), and prints what was kept.
"""

import argparse
import json
import os
import random
import sys
from collections import Counter

sys.path.insert(0, os.path.dirname(__file__))
from check import slotted  # noqa: E402
from facts import serialize  # noqa: E402


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("inputs", nargs="+")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    pairs, seen, dropped = [], set(), Counter()
    for path in args.inputs:
        for line in open(path, encoding="utf-8"):
            row = json.loads(line)
            m = row["moment"]
            for tone, title in row["titles"].items():
                t = slotted(title, m)
                if t is None:
                    dropped[tone] += 1
                    continue
                src = serialize(m, tone)
                if (src, t.lower()) in seen:
                    continue
                seen.add((src, t.lower()))
                pairs.append({"src": src, "tgt": t})
    random.Random(1).shuffle(pairs)
    os.makedirs(args.out, exist_ok=True)
    with open(os.path.join(args.out, "pairs.jsonl"), "w", encoding="utf-8") as f:
        for p in pairs:
            f.write(json.dumps(p, ensure_ascii=False) + "\n")
    openings = Counter(p["tgt"].split()[0].lower() for p in pairs)
    print(f"{len(pairs)} pairs kept, dropped {sum(dropped.values())} {dict(dropped)}")
    print("most common first words:", openings.most_common(12))


if __name__ == "__main__":
    main()
