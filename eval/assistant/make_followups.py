"""Two-turn training data for the planner's follow-ups, made locally.

    python eval/assistant/make_followups.py --n 8000 --out train-followups.jsonl

Each example is one earlier exchange (a request and the plan written for
it) and a follow-up whose label is the whole updated plan: refine, widen,
switch, turn into an album, act on found clutter, or start over. The
earlier turn comes from make_training_data_local's generator, so the same
large vocabularies apply and nothing from the test sets is used. Labels
are built from the slots, so they are right by construction.
"""

import argparse
import json
import random
from pathlib import Path

import make_training_data_local as base

HERE = Path(__file__).parent


class Followups:
    def __init__(self, gen, rnd):
        self.g = gen
        self.r = rnd

    def first(self):
        """An earlier request worth following up on."""
        kind = self.r.choices(["search", "album", "find_junk", "cleanup"], [0.72, 0.1, 0.1, 0.08])[0]
        return getattr(self.g, kind)()

    def follow(self, prev_plan):
        r, g = self.r, self.g
        p = dict(prev_plan)
        do = p["do"]
        options = []
        if do in ("search", "album", "add_to_album"):
            options += ["add_person", "swap_person", "place", "when", "what", "videos", "to_album",
                        "add_to", "new_topic", "chat"]
            if len(p.get("people", [])) >= 2:
                options.append("drop_person")
            if "place" in p:
                options.append("drop_place")
            if "when" in p:
                options.append("drop_when")
            if p.get("media") == "video":
                options.append("not_only_videos")
            if do == "album" and "title" not in p:
                options += ["name_album"] * 2
        elif do == "find_junk":
            options += ["act_on_junk"] * 3 + ["junk_when", "new_topic", "chat"]
        else:  # cleanup
            options += ["junk_when", "other_junk", "new_topic", "chat"]
        move = r.choice(options)
        person = lambda: g.pick(g.people)[0]

        if move == "add_person":
            who = person()
            p["people"] = p.get("people", []) + [who]
            text = r.choice(["only the ones with {w}", "with {w} too", "and {w}", "{w} as well",
                             "the ones where {w} is there too", "add {w}"]).format(w=who)
        elif move == "swap_person":
            who = person()
            p["people"] = [who]
            text = r.choice(["what about {w}?", "show {w} instead", "now {w}", "same for {w}"]).format(w=who)
        elif move == "drop_person":
            gone = r.choice(p["people"])
            p["people"] = [x for x in p["people"] if x != gone]
            text = r.choice(["without {w}", "not {w}", "leave out {w}", "just the others, no {w}"]).format(w=gone)
        elif move == "place":
            where = g.pick(g.places)[0]
            p["place"] = where
            text = r.choice(["in {x}", "what about {x}?", "at {x} instead", "only in {x}", "from {x}"]).format(x=where)
        elif move == "drop_place":
            text = r.choice(["anywhere", "everywhere, not just {x}", "any place", "not only {x}"]).format(x=p["place"])
            del p["place"]
        elif move == "when":
            when = g.pick(g.dates)[0]
            p["when"] = when
            text = r.choice(["from {x}", "and {x}?", "same but {x}", "only {x}", "in {x}"]).format(x=when)
        elif move == "drop_when":
            text = r.choice(["any time", "all years", "whenever", "from any year"])
            del p["when"]
        elif move == "what":
            thing = g.pick(g.things)[0]
            p["what"] = thing
            text = r.choice(["with a {x}", "only the {x} ones", "at the {x}", "with the {x}",
                             "where there's a {x}"]).format(x=thing)
        elif move == "videos":
            p["media"] = "video"
            text = r.choice(["just the videos", "videos of them", "only clips", "any videos?",
                             "show the videos"])
        elif move == "not_only_videos":
            del p["media"]
            text = r.choice(["photos too, not just videos", "not only videos", "photos as well"])
        elif move == "to_album":
            p["do"] = "album"
            p.pop("title", None)
            if r.random() < 0.4:
                p["title"] = g.pick(g.albums)[0]
                text = r.choice(["save these as an album called {t}", "make that an album named {t}",
                                 "put these in a new album called {t}"]).format(t=p["title"])
            else:
                text = r.choice(["make that an album", "save these as an album", "put these in a new album",
                                 "album please", "turn this into an album"])
        elif move == "name_album":
            p["title"] = g.pick(g.albums)[0]
            text = r.choice(["call it {t}", "name it {t}", "title it {t}"]).format(t=p["title"])
        elif move == "add_to":
            p["do"] = "add_to_album"
            p["title"] = g.pick(g.albums)[0]
            text = r.choice(["add them to the {t} album", "put these in {t}", "add these to my {t} album",
                             "move them into the {t} album"]).format(t=p["title"])
        elif move == "act_on_junk":
            p["do"] = "cleanup"
            text = r.choice(["delete them", "get rid of those", "remove them", "trash them all",
                             "ok delete"])
        elif move == "junk_when":
            when = g.pick(g.dates)[0]
            p["when"] = when
            text = r.choice(["only from {x}", "just the ones from {x}", "from {x}"]).format(x=when)
        elif move == "other_junk":
            kind = r.choice([k for k in base.JUNK if k != p.get("junk")])
            p = {"do": "cleanup", "junk": kind}
            text = "and {w} too".format(w=r.choice(base.JUNK[kind]))
        elif move == "new_topic":
            return self.first()
        else:  # chat
            return r.choice(["thanks", "thank you!", "great", "cool, thanks", "perfect", "nice"]), {"do": "chat"}
        return text, p


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=8000)
    ap.add_argument("--out", default="train-followups.jsonl")
    ap.add_argument("--seed", type=int, default=11)
    args = ap.parse_args()
    banned, test_requests = base.load_test_vocab()
    for line in (HERE / "cases_followup.jsonl").read_text(encoding="utf-8").splitlines():
        if line.strip():
            test_requests.add(" ".join(json.loads(line)["request"].lower().split()))
    gen = base.Gen(random.Random(args.seed), banned)
    fol = Followups(gen, random.Random(args.seed + 1))
    spec = json.loads((HERE / "tools.json").read_text(encoding="utf-8"))["plan"]
    order = list(spec["schema"]["properties"])
    dump = lambda plan: json.dumps(base.in_schema_order(plan, order), separators=(",", ":"))
    rows, seen = [], set()
    while len(rows) < args.n:
        first_text, first_plan = fol.first()
        text, plan = fol.follow(first_plan)
        key = (first_text.lower(), text.lower())
        if key in seen or " ".join(text.lower().split()) in test_requests:
            continue
        seen.add(key)
        rows.append({"messages": [
            {"role": "system", "content": spec["system_prompt"]},
            {"role": "user", "content": first_text},
            {"role": "assistant", "content": dump(first_plan)},
            {"role": "user", "content": text},
            {"role": "assistant", "content": dump(plan)},
        ]})
    Path(args.out).write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    print(f"{len(rows)} two-turn examples -> {args.out}")


if __name__ == "__main__":
    main()
