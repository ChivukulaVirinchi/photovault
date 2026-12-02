"""Score a model on the Assistant test set.

Plays each request in cases.jsonl through the same tool loop the app runs
(same system prompt and tools, from tools.json), against any
OpenAI-compatible endpoint: a local llama-server, OpenRouter, a fine-tune
being trained. Tools answer from a small made-up library, so no real
photos are involved. A case passes when the last tool called, and what it
was called with, match what the case expects.

    python eval/assistant/run_eval.py --base-url http://127.0.0.1:8080/v1
    python eval/assistant/run_eval.py --base-url https://openrouter.ai/api/v1 \\
        --model deepseek/deepseek-v4-flash --key $OPENROUTER_KEY --limit 40

Standard library only.
"""

import argparse
import json
import re
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).parent
MAX_STEPS = 8  # same as the app
TERMINAL = {"preview_album", "preview_trash", "ask_user", "add_photos_to_album"}

PEOPLE = {"amma": 1, "nanna": 2, "ravi": 3, "asha": 4, "priya": 5}
PLACES = {"goa": "India", "pune": "India", "hyderabad": "India", "bern": "Switzerland",
          "paris": "France", "tokyo": "Japan"}
ALBUMS = [{"id": 10, "name": "Family"}, {"id": 11, "name": "Goa 2019"}]
JUNK = {"screenshot": 310, "document": 86, "forward": 1240, "accidental": 52, "screen_photo": 9}
DATE_WORDS = re.compile(r"\b(19|20)\d\d\b|january|february|march|april|may|june|july|august|"
                        r"september|october|november|december|summer|winter|diwali|christmas|last|yesterday",
                        re.I)


class Library:
    """Answers tool calls the way Smriti would, for a made-up library."""

    def __init__(self, people=None, places=None):
        self.people = people or PEOPLE
        self.places = places or PLACES
        self.result = []
        self.calls = []

    def call(self, name, args):
        self.calls.append((name, args))
        if name == "resolve_people":
            found, missing = [], []
            for q in args.get("queries", []):
                pid = self.people.get(q.strip().lower())
                (found if pid else missing).append({"id": pid, "name": q.strip().title()} if pid else q)
            return {"matches": found, "missing": missing}
        if name == "resolve_places":
            found, missing = [], []
            for q in args.get("queries", []):
                key = q.strip().lower()
                if key in self.places:
                    found.append({"city": key.title(), "country": self.places[key], "label": key.title()})
                else:
                    missing.append(q)
            return {"matches": found, "missing": missing}
        if name == "resolve_date_range":
            phrase = args.get("phrase", "")
            return {"date": {"label": phrase, "start": "2019-01-01", "end": "2019-12-31"}
                    if DATE_WORDS.search(phrase) else None}
        if name == "search_photos":
            self.result = list(range(100, 142))
            return {"count": len(self.result), "photo_ids": self.result,
                    "sample": [{"id": i, "date_taken": "2019-06-01"} for i in self.result[:5]]}
        if name == "search_albums":
            q = args.get("query", "").lower()
            return {"albums": [a for a in ALBUMS if q in a["name"].lower()] or ALBUMS}
        if name == "find_junk":
            kind = args.get("kind")
            groups = [{"kind": k, "count": n} for k, n in JUNK.items() if kind in (None, k)]
            self.result = list(range(1000, 1000 + sum(g["count"] for g in groups)))
            return {"total": len(self.result), "groups": groups}
        if name in TERMINAL:
            return {"approval_required": True, "count": len(self.result)}
        return {"error": f"unknown tool {name}"}


def chat(base_url, model, key, messages, tools, temperature=0.2):
    body = {"model": model, "messages": messages, "temperature": temperature, "max_tokens": 400}
    if tools:
        body.update(tools=tools, tool_choice="auto")
    req = urllib.request.Request(base_url.rstrip("/") + "/chat/completions",
                                 data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json",
                                          **({"Authorization": f"Bearer {key}"} if key else {})})
    with urllib.request.urlopen(req, timeout=120) as res:
        return json.load(res)["choices"][0]["message"]


def run_case(case, spec, args, lib=None):
    """Play one request. Returns the tool calls, whether the run finished
    within the app's step limit, and the whole conversation."""
    lib = lib or Library()
    state = ("State: active photos: 5000; current result set: 0 photos; pending album preview: none; "
             "current album: none; semantic search: available. For references like this, these, those, "
             "or previous results, use the current_result_ids recorded in recent conversation history.")
    messages = [{"role": "system", "content": spec["system_prompt"] + "\n" + state},
                {"role": "user", "content": case["request"]}]
    for _ in range(MAX_STEPS):
        msg = chat(args.base_url, args.model, args.key, messages, spec["tools"])
        calls = msg.get("tool_calls") or []
        if not calls:
            messages.append({"role": "assistant", "content": msg.get("content") or ""})
            return lib.calls, True, messages
        messages.append({"role": "assistant", "content": msg.get("content") or "", "tool_calls": calls})
        done = False
        for c in calls:
            name = c["function"]["name"]
            try:
                fargs = json.loads(c["function"].get("arguments") or "{}")
            except json.JSONDecodeError:
                fargs = {}
            try:
                out = lib.call(name, fargs if isinstance(fargs, dict) else {})
            except (AttributeError, TypeError, KeyError) as err:
                # Malformed arguments: the app answers with an error too.
                out = {"error": f"invalid arguments: {err}"}
            messages.append({"role": "tool", "tool_call_id": c.get("id", name), "name": name,
                             "content": json.dumps(out)})
            done |= name in TERMINAL
        if done:
            return lib.calls, True, messages
    # Like the app: a run still calling tools after MAX_STEPS has failed.
    return lib.calls, False, messages


def judge(case, calls, finished=True, person_ids=None):
    """Why the case failed, or None when it passed."""
    if not finished:
        return f"never finished ({MAX_STEPS} steps)"
    e = case["expect"]
    names = [n for n, _ in calls]
    action = [n for n in names if n not in {"resolve_people", "resolve_places", "resolve_date_range",
                                            "search_albums"}]
    final = action[-1] if action else "none"
    if final != e["final"]:
        return f"ended with {final}, expected {e['final']}"
    last_args = next((a for n, a in reversed(calls) if n == final), {})
    search = next((a for n, a in reversed(calls) if n == "search_photos"), {})
    asked = {q.lower() for n, a in calls if n == "resolve_people" for q in a.get("queries", [])}
    ids = person_ids or PEOPLE
    for p in e.get("people", []):
        if ids[p.lower()] not in search.get("person_ids", []) and p.lower() not in asked:
            return f"missed person {p}"
    places = {q.lower() for n, a in calls if n == "resolve_places" for q in a.get("queries", [])}
    places |= {(pl.get("city") or pl.get("label") or "").lower() for pl in search.get("places", [])}
    for pl in e.get("places", []):
        if pl.lower() not in places:
            return f"missed place {pl}"
    if e.get("date") and not (search.get("date_phrase") or any(n == "resolve_date_range" for n in names)):
        return "missed the date"
    if e.get("semantic") and e["semantic"].split()[-1] not in (search.get("semantic_text") or "").lower():
        return f"missed '{e['semantic']}' in semantic_text"
    if e.get("media_type") and search.get("media_type") != e["media_type"]:
        return f"media_type {search.get('media_type')!r}"
    junk_kinds = [a.get("kind") for n, a in calls if n == "find_junk"]
    if e.get("junk_kind") and e["junk_kind"] not in junk_kinds:
        return f"find_junk kind {junk_kinds}"
    if e.get("junk") and not junk_kinds:
        return "never looked for junk"
    if final == "preview_trash" and not (last_args.get("use_current_result_set") or last_args.get("photo_ids")):
        return "preview_trash without photos"
    return None


def plan_call(spec, args, request):
    """The on-device Assistant's one call: a request in, a JSON plan out."""
    body = {"model": args.model, "temperature": 0, "max_tokens": 96,
            "messages": [{"role": "system", "content": spec["plan"]["system_prompt"]},
                         {"role": "user", "content": request}],
            "response_format": {"type": "json_schema",
                                "json_schema": {"name": "plan", "schema": spec["plan"]["schema"]}}}
    req = urllib.request.Request(args.base_url.rstrip("/") + "/chat/completions",
                                 data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json",
                                          **({"Authorization": f"Bearer {args.key}"} if args.key else {})})
    with urllib.request.urlopen(req, timeout=120) as res:
        return json.loads(json.load(res)["choices"][0]["message"]["content"])


def norm(text):
    return re.sub(r"\s+", " ", str(text or "").strip().lower())


def judge_plan(want, got):
    """Why a plan is wrong, or None. Wording may differ; meaning may not."""
    if got.get("do") != want["do"]:
        return f"do={got.get('do')}, expected {want['do']}"
    if {norm(p) for p in got.get("people", [])} != {norm(p) for p in want.get("people", [])}:
        return f"people={got.get('people')}"
    for key in ("place", "when", "media", "junk"):
        if norm(got.get(key)) != norm(want.get(key)):
            return f"{key}={got.get(key)!r}, expected {want.get(key)!r}"
    if want.get("what") and norm(want["what"]).split()[-1] not in norm(got.get("what")):
        return f"what={got.get('what')!r}"
    if want.get("album") and norm(want["album"]) != norm(got.get("album")):
        return f"album={got.get('album')!r}"
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-url", required=True)
    ap.add_argument("--model", default="local")
    ap.add_argument("--key", default=None)
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--out", default=None, help="write per-case results as JSONL")
    ap.add_argument("--mode", choices=["tools", "plan"], default="plan",
                    help="plan: the on-device one-call planner; tools: the online tool loop")
    args = ap.parse_args()

    spec = json.loads((HERE / "tools.json").read_text(encoding="utf-8"))
    cases = [json.loads(l) for l in (HERE / "cases.jsonl").read_text(encoding="utf-8").splitlines() if l]
    if args.limit:
        step = max(1, len(cases) // args.limit)
        cases = cases[::step][: args.limit]

    results, by_final, started = [], {}, time.time()
    for case in cases:
        t0 = time.time()
        try:
            if args.mode == "plan":
                calls = plan_call(spec, args, case["request"])
                why = judge_plan(case["plan"], calls)
            else:
                calls, finished, _ = run_case(case, spec, args)
                why = judge(case, calls, finished)
        except Exception as err:  # a crash is a failure, not a stop
            calls, why = [], f"error: {err}"
        results.append({"id": case["id"], "request": case["request"], "pass": why is None,
                        "why": why, "calls": calls, "seconds": round(time.time() - t0, 2)})
        tally = by_final.setdefault(case["plan"]["do"] if args.mode == "plan" else case["expect"]["final"], [0, 0])
        tally[0] += why is None
        tally[1] += 1
        print(f"{'ok  ' if why is None else 'FAIL'} {case['id']} {case['request'][:50]:50} {why or ''}",
              flush=True)

    passed = sum(r["pass"] for r in results)
    print(f"\n{passed}/{len(results)} passed ({100 * passed / max(1, len(results)):.0f}%) "
          f"in {time.time() - started:.0f}s, "
          f"{sum(r['seconds'] for r in results) / max(1, len(results)):.1f}s per request")
    for final, (ok, n) in sorted(by_final.items()):
        print(f"  {final:20} {ok}/{n}")
    if args.out:
        Path(args.out).write_text("".join(json.dumps(r) + "\n" for r in results), encoding="utf-8")


if __name__ == "__main__":
    main()
