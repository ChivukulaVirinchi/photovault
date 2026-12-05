"""Make the planner's training data safe to score against the test set.

    python eval/assistant/clean_training_data.py raw-train.jsonl train.jsonl

- Drops every example whose request is also a test request (cases.jsonl or
  cases_natural.jsonl), so the test sets stay unseen.
- Repairs labels that left out a place the request names. The training
  names come from make_training_data.py's lists, but a few templates spell
  a place out ("... in Goa"), and those examples lost it.
- Drops exact repeats.

Standard library only.
"""

import json
import sys
from pathlib import Path

import make_cases
import make_training_data as mtd

HERE = Path(__file__).parent
ORDER = list(json.loads((HERE / "tools.json").read_text(encoding="utf-8"))["plan"]["schema"]["properties"])
PLACES = sorted(set(make_cases.PLACES) | set(mtd.TRAIN_PLACES), key=len, reverse=True)


def test_requests():
    seen = set()
    for name in ("cases.jsonl", "cases_natural.jsonl"):
        path = HERE / name
        if path.exists():
            for line in path.read_text(encoding="utf-8").splitlines():
                if line.strip():
                    seen.add(" ".join(json.loads(line)["request"].lower().split()))
    return seen


def main():
    src, dst = sys.argv[1], sys.argv[2]
    tests = test_requests()
    kept, dropped_test, repaired, repeats = [], 0, 0, 0
    seen = set()
    for line in Path(src).read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        row = json.loads(line)
        request = row["messages"][1]["content"]
        key = " ".join(request.lower().split())
        if key in tests:
            dropped_test += 1
            continue
        plan = json.loads(row["messages"][2]["content"])
        if plan.get("do") != "chat" and "place" not in plan:
            low = f" {request.lower()} "
            hit = next((p for p in PLACES if f" {p.lower()} " in low
                        or f" {p.lower()}?" in low or f" {p.lower()}." in low), None)
            if hit:
                plan["place"] = hit
                repaired += 1
        # Keys in the schema's order: the app's JSON grammar enforces it, and a
        # model trained on another order fights the grammar mid-answer.
        row["messages"][2]["content"] = json.dumps({k: plan[k] for k in ORDER if k in plan},
                                                   separators=(",", ":"))
        whole = json.dumps(row, sort_keys=True)
        if whole in seen:
            repeats += 1
            continue
        seen.add(whole)
        kept.append(row)
    Path(dst).write_text("".join(json.dumps(r) + "\n" for r in kept), encoding="utf-8")
    print(f"kept {len(kept)}; dropped {dropped_test} test requests and {repeats} repeats; "
          f"repaired {repaired} missing places")


if __name__ == "__main__":
    main()
