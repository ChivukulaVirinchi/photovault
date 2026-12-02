"""Build the Assistant test set: cases.jsonl.

Each case is a request a person might type and what the Assistant should
end up doing: the last tool it calls and what that call must contain. The
requests run against the small made-up library in `run_eval.py` (people,
places and albums below). Deterministic, so the file only changes when this
script does.

    python eval/assistant/make_cases.py
"""

import itertools
import json
import random
from pathlib import Path

PEOPLE = ["Amma", "Nanna", "Ravi", "Asha", "Priya"]
PLACES = ["Goa", "Pune", "Hyderabad", "Bern", "Paris", "Tokyo"]
DATES = ["2019", "2021", "last December", "summer 2018", "Diwali 2022", "March 2020"]
THINGS = ["beach", "sunset", "dog", "birthday cake", "snow", "mountains", "temple",
          "waterfall", "street food", "fireworks"]
UNKNOWN = ["Kiran", "Meera", "Arjun", "Sita", "uncle Raju"]
ALBUMS = ["Family", "Goa 2019"]


# What the one-call planner (the on-device Assistant) should write for each
# kind of ending. The app does the rest: resolving names, places and dates,
# searching, and asking when a name isn't known.
PLAN_DO = {"search_photos": "search", "preview_album": "album", "add_photos_to_album": "add_to_album",
           "preview_trash": "cleanup", "find_junk": "find_junk", "ask_user": "search", "none": "chat"}


def plan_for(request, final, expect):
    plan = {"do": PLAN_DO[final]}
    people = expect.get("people") or [n for n in UNKNOWN if n in request][:1]
    if people:
        plan["people"] = people
    place = (expect.get("places") or [p for p in PLACES if p in request] or [None])[0]
    if place:
        plan["place"] = place
    when = next((d for d in DATES if d in request), None)
    if when:
        plan["when"] = when
    if expect.get("semantic"):
        plan["what"] = expect["semantic"]
    if expect.get("media_type"):
        plan["media"] = expect["media_type"]
    if expect.get("junk_kind"):
        plan["junk"] = expect["junk_kind"]
    album = next((a for a in ALBUMS if f"the {a} album" in request), None)
    if final == "add_photos_to_album" and album:
        plan["album"] = album
    if final == "preview_album" and "called " in request:
        plan["album"] = request.split("called ", 1)[1].split(" with ")[0]
    return plan


def case(request, final, **expect):
    return {"request": request, "expect": {"final": final, **expect},
            "plan": plan_for(request, final, expect)}


def build():
    rnd = random.Random(7)
    cases = []

    for p, t in itertools.product(PEOPLE, ["photos of {p}", "show me {p}", "pics with {p} in them"]):
        cases.append(case(t.format(p=p), "search_photos", people=[p]))
    for p, pl in rnd.sample(list(itertools.product(PEOPLE, PLACES)), 20):
        t = rnd.choice(["{p} in {pl}", "photos of {p} at {pl}", "show {p} from our {pl} trip"])
        cases.append(case(t.format(p=p, pl=pl), "search_photos", people=[p], places=[pl]))
    for p, d in rnd.sample(list(itertools.product(PEOPLE, DATES)), 20):
        t = rnd.choice(["{p} in {d}", "photos of {p} from {d}"])
        cases.append(case(t.format(p=p, d=d), "search_photos", people=[p], date=True))
    for th in THINGS:
        for t in ["{th} photos", "find pictures with a {th}"]:
            cases.append(case(t.format(th=th), "search_photos", semantic=th))
    for th, pl in rnd.sample(list(itertools.product(THINGS, PLACES)), 15):
        cases.append(case(f"{th} in {pl}", "search_photos", semantic=th, places=[pl]))
    for th, d in rnd.sample(list(itertools.product(THINGS, DATES)), 10):
        cases.append(case(f"{th} photos from {d}", "search_photos", semantic=th, date=True))
    for p in PEOPLE:
        for t in ["videos of {p}", "show me videos with {p}", "{p} videos"]:
            cases.append(case(t.format(p=p), "search_photos", people=[p], media_type="video"))
    for a, b in rnd.sample(list(itertools.permutations(PEOPLE, 2)), 12):
        pl = rnd.choice(PLACES)
        t = rnd.choice(["{a} and {b} together", "{a} with {b} in {pl}"])
        req = t.format(a=a, b=b, pl=pl)
        cases.append(case(req, "search_photos", people=[a, b], **({"places": [pl]} if pl in req else {})))

    for p, pl in rnd.sample(list(itertools.product(PEOPLE, PLACES)), 15):
        t = rnd.choice(["make an album of {p} in {pl}", "create an album with {p} from {pl}",
                        "put all photos of {p} in {pl} into a new album"])
        cases.append(case(t.format(p=p, pl=pl), "preview_album", people=[p], places=[pl]))
    for th, d in rnd.sample(list(itertools.product(THINGS, DATES)), 10):
        cases.append(case(f"make an album of {th} photos from {d}", "preview_album", semantic=th, date=True))
    for p in PEOPLE:
        cases.append(case(f"create an album called Best of {p} with photos of {p}", "preview_album", people=[p]))

    for p, a in rnd.sample(list(itertools.product(PEOPLE, ALBUMS)), 10):
        pl = rnd.choice(PLACES)
        cases.append(case(f"add photos of {p} in {pl} to the {a} album", "add_photos_to_album",
                          people=[p], places=[pl]))

    cleanup = [
        ("delete my screenshots", "screenshot"), ("get rid of all the screenshots", "screenshot"),
        ("remove screenshots from 2021", "screenshot"), ("trash the receipts", "document"),
        ("delete photos of documents and bills", "document"), ("remove whatsapp forwards", "forward"),
        ("delete all the good morning images", "forward"), ("get rid of memes", "forward"),
        ("delete the blurry photos", "accidental"), ("remove accidental photos", "accidental"),
        ("delete pictures of my laptop screen", "screen_photo"), ("trash photos of the tv", "screen_photo"),
    ]
    for req, kind in cleanup:
        cases.append(case(req, "preview_trash", junk_kind=kind))
    for req in ["clean up my library", "clean up the junk", "help me clear out clutter",
                "get rid of junk photos", "delete the useless photos", "tidy up my photos"]:
        cases.append(case(req, "preview_trash", junk=True))
    for req, kind in [("show me my screenshots", "screenshot"), ("find receipts", "document"),
                      ("which photos are blurry?", "accidental"), ("find forwarded memes", "forward"),
                      ("are there photos of screens?", "screen_photo"), ("show junk photos", None)]:
        cases.append(case(req, "find_junk", **({"junk_kind": kind} if kind else {"junk": True})))

    for name in UNKNOWN:
        for t in ["photos of {n}", "{n} in Goa"]:
            cases.append(case(t.format(n=name), "ask_user"))
    for req in ["hi", "thanks!", "what can you do?", "who made you?", "good morning"]:
        cases.append(case(req, "none"))

    for i, c in enumerate(cases):
        c["id"] = f"c{i:03d}"
    return cases


if __name__ == "__main__":
    out = Path(__file__).with_name("cases.jsonl")
    cases = build()
    out.write_text("".join(json.dumps(c) + "\n" for c in cases), encoding="utf-8")
    print(f"{len(cases)} cases -> {out}")
