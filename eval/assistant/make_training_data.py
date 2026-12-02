"""Make fine-tuning data for the on-device Assistant's planner.

The planner turns a request into one small JSON plan (see `plan` in
tools.json). Requests come from the test set's templates, with names and
places the test set never uses, so it stays unseen. Each label comes from
the template, so it's right by construction; a teacher model (DeepSeek,
Claude Haiku, anything OpenAI-compatible) only rewrites the request the way
people type, and a rewrite is kept only if every name, place, date and
thing in the label still appears in it.

    python eval/assistant/make_training_data.py --base-url https://api.deepseek.com \\
        --model deepseek-flash --key $KEY --rounds 12 --out train.jsonl

One chat-format example per line: {"messages": [system, user, assistant]}.
Standard library only.
"""

import argparse
import json
import random
import re
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import make_cases
import run_eval

HERE = Path(__file__).parent

# Different from the test set's, so a model can't pass it by memory.
TRAIN_PEOPLE = ["Lakshmi", "Venkat", "Divya", "Rahul", "Ananya", "Grandpa", "Sunita", "Karthik",
                "Maya", "Joseph", "Fatima", "Wei", "Mom", "Dad", "Chinni", "Bala"]
TRAIN_PLACES = ["Mysore", "Ooty", "Jaipur", "Kochi", "London", "Lisbon", "Bali", "Singapore",
                "Zurich", "Dubai", "Munnar", "Shimla", "New York", "Kyoto"]
TRAIN_DATES = ["2017", "2020", "2023", "last summer", "Christmas 2019", "January 2021",
               "Onam 2022", "last year", "winter 2016", "May 2015"]
TRAIN_THINGS = ["lake", "rainbow", "cat", "wedding", "garden", "bicycle", "temple festival", "rain",
                "kites", "boat", "graduation", "pizza"]
TRAIN_UNKNOWN = ["Gopal", "Lina", "aunty Rekha", "Tom"]
TRAIN_ALBUMS = ["Holidays", "Kids", "Wedding 2018"]

REWRITE = ("Rewrite this request to a photo app the way a real person might type it: casual, "
           "sometimes lowercase, sometimes short, sometimes polite, sometimes Indian English. "
           "Keep every name, place, date and object word exactly as written. Reply with the "
           "rewritten request only.")


def training_cases(rnd):
    """The test set's request shapes, with the training names and places."""
    make_cases.PEOPLE = rnd.sample(TRAIN_PEOPLE, 5)
    make_cases.PLACES = rnd.sample(TRAIN_PLACES, 6)
    make_cases.DATES = rnd.sample(TRAIN_DATES, 6)
    make_cases.THINGS = rnd.sample(TRAIN_THINGS, 10)
    make_cases.UNKNOWN = TRAIN_UNKNOWN
    make_cases.ALBUMS = rnd.sample(TRAIN_ALBUMS, 2)
    return make_cases.build()


def keeps_meaning(text, plan):
    """Every name, place, date, thing and album in the plan is still there."""
    low = text.lower()
    words = list(plan.get("people", []))
    words += [plan[k] for k in ("place", "when", "album") if isinstance(plan.get(k), str)]
    if plan.get("what"):
        words.append(plan["what"].split()[-1])
    return all(w.lower() in low for w in words)


def example(system, request, plan):
    answer = json.dumps(plan, separators=(",", ":"))
    return {"messages": [{"role": "system", "content": system},
                         {"role": "user", "content": request},
                         {"role": "assistant", "content": answer}]}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-url", required=True)
    ap.add_argument("--model", required=True)
    ap.add_argument("--key", default=None)
    ap.add_argument("--rounds", type=int, default=10, help="template passes, each with new names")
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--out", default="train.jsonl")
    ap.add_argument("--seed", type=int, default=1)
    args = ap.parse_args()

    system = json.loads((HERE / "tools.json").read_text(encoding="utf-8"))["plan"]["system_prompt"]
    rnd = random.Random(args.seed)
    cases = [c for _ in range(args.rounds) for c in training_cases(rnd)]

    def rewrite(case):
        try:
            msg = run_eval.chat(args.base_url, args.model, args.key,
                                [{"role": "system", "content": REWRITE},
                                 {"role": "user", "content": case["request"]}], tools=[])
            text = re.sub(r"\s+", " ", (msg.get("content") or "").strip().strip('"'))
        except Exception:
            return None
        return text if 0 < len(text) < 200 and keeps_meaning(text, case["plan"]) else None

    kept = 0
    with open(args.out, "w", encoding="utf-8") as out, ThreadPoolExecutor(args.workers) as pool:
        for case, text in zip(cases, pool.map(rewrite, cases)):
            out.write(json.dumps(example(system, case["request"], case["plan"])) + "\n")
            kept += 1
            if text and text.lower() != case["request"].lower():
                out.write(json.dumps(example(system, text, case["plan"])) + "\n")
                kept += 1
            print(f"{kept} examples", end="\r", flush=True)
    print(f"\n{kept} examples from {len(cases)} requests -> {args.out}")


if __name__ == "__main__":
    main()
