"""Planner training data made locally, with no model or API involved.

    python eval/assistant/make_training_data_local.py --n 14000 --out train-local.jsonl

Every example is built from a template and the plan is written from the
same slots, so every label is right by construction. The vocabularies are
large (so the model learns to copy whatever people, places, dates and
things a request names, rather than a short list of them) and leave out
every name, place, date, thing and album that appears in the test sets
(cases.jsonl, cases_natural.jsonl, cases_natural2.jsonl), so scores on
them measure what the model can do with words it never saw. Standard
library only.
"""

import argparse
import json
import random
from pathlib import Path

HERE = Path(__file__).parent

PEOPLE = """Lakshmi Venkat Divya Rahul Ananya Sunita Karthik Maya Joseph Fatima Wei Chinni Bala
Anil Bhavana Charan Deepa Esha Farhan Gauri Harish Indu Jaya Kavya Lalitha Madhu Naveen Ojas Pallavi
Rohan Sneha Tarun Uma Varun Yamini Zara Aditi Bhargav Chaitra Dinesh Eshwar Geetha Hema Ishaan
Jyothi Kiranmayi Leela Manoj Nandini Omkar Padma Raghav Sahana Teja Usha Vamsi Yash Zoya Sam Alex
Emma Liam Noah Olivia Sophia Lucas Mia Ethan Chloe Daniel Grace Henry Isla Jack Lily Max Nora Oscar
Ruby Theo Ava Ben Clara David Ella Finn Hannah Ivan Julia Kai Luna Marco Nina Omar Pia Quinn Rosa
Sara Tom Vera Will Yusuf Ahmed Aisha Hassan Layla Mei Hiro Yuki Kenji Sakura Min Jun Soo Chen Lin
Grandma Grandpa Ammamma Thatha Nanamma Mama Chitti Pinni Babai Atta Bava Akka Anna Thammudu Chelli
Mom Dad Papa Mummy Daddy""".split()
TITLED = ["aunt Kamala", "uncle Suresh", "cousin Rani", "aunty Lata", "uncle Mohan", "grandma Rose",
          "baby Aarav", "little Ishita", "Dr. Rao", "Mr. Sharma"]

PLACES = """Mysore Ooty Jaipur Kochi London Lisbon Bali Singapore Zurich Dubai Munnar Shimla Kyoto
Chennai Bangalore Mumbai Delhi Kolkata Agra Udaipur Varanasi Rishikesh Darjeeling Coorg Hampi Pondicherry
Madurai Tirupati Vizag Warangal Nagpur Ahmedabad Amritsar Leh Manali Gangtok Shillong Kodaikanal Alleppey
Rome Venice Florence Milan Madrid Barcelona Seville Porto Berlin Munich Vienna Prague Budapest Amsterdam
Brussels Dublin Edinburgh Oslo Stockholm Copenhagen Helsinki Reykjavik Athens Santorini Istanbul Cairo
Nairobi Cape Town Marrakesh Doha Muscat Bangkok Phuket Hanoi Seoul Osaka Kathmandu Colombo Male Sydney
Melbourne Auckland Toronto Vancouver Chicago Boston Seattle Miami Denver Austin Lima Cusco Havana""".split()
PLACES += ["New York", "San Francisco", "Los Angeles", "Hong Kong", "Kuala Lumpur", "Rio de Janeiro",
           "Buenos Aires", "Mexico City", "Abu Dhabi", "Sri Lanka", "Thailand", "Switzerland", "Japan",
           "Kerala", "Rajasthan", "Kashmir", "Iceland", "Scotland", "Yellowstone", "the Alps"]

THINGS = """lake rainbow cat wedding garden bicycle kites boat graduation pizza river forest desert castle
bridge train flowers butterfly elephant horse cow parrot peacock monkey tiger lion giraffe fish aquarium
stars moon clouds fog lightning storm rain autumn_leaves tulips roses lotus sunflowers bonsai tree
lighthouse harbour pier cliffs cave volcano glacier valley meadow farm vineyard paddy_fields tea_gardens
skyline night_lights neon bazaar market festival parade concert stage dance cricket football tennis
swimming_pool picnic barbecue campfire tent hiking_trail road_trip car motorbike airplane airport
balloons candles gifts christmas_tree rangoli lamps kolam mehndi saree selfie group_photo baby puppy
kitten family_dinner breakfast coffee ice_cream chocolate biryani dosa noodles sushi fruit mango
library museum statue painting church mosque palace fort ruins waterfront boardwalk carnival zoo
playground school classroom office laptop books guitar piano drums sculpture graffiti""".split()
THINGS = [t.replace("_", " ") for t in THINGS]
THINGS += ["hot air balloon", "tea gardens", "paddy fields", "night market", "sand castle", "snowman",
           "rose garden", "fishing boat", "vintage car", "steam train", "fairy lights", "kite festival",
           "wedding cake", "graduation gown", "school uniform", "temple elephant", "beach volleyball"]

MONTHS = ["January", "February", "April", "May", "June", "July", "August", "September", "October",
          "November"]
FESTIVALS = ["Christmas", "Onam", "Holi", "Eid", "Sankranti", "Pongal", "Ugadi", "Dussehra", "Ganesh Chaturthi",
             "New Year", "Thanksgiving", "Easter", "Navratri", "Rakhi"]
SEASONS = ["summer", "winter", "spring", "monsoon", "autumn"]
YEARS = [str(y) for y in range(1998, 2026) if y not in (2018, 2019, 2020, 2021, 2022)]

ALBUM_NAMES = ["Holidays", "Kids", "Wedding 2018", "Road Trips", "Best of 2023", "Our Home", "Friends",
               "Grandparents", "Beach Days", "Travel", "School Days", "Festivals", "Pets", "Food", "Hikes"]

JUNK = {
    "screenshot": ["screenshots", "screen grabs", "screen captures", "screenshot images"],
    "document": ["receipts", "bills", "documents", "photos of documents", "invoices", "scanned papers",
                 "pictures of forms", "ID card photos"],
    "forward": ["whatsapp forwards", "forwarded images", "memes", "good morning images", "greeting images",
                "good night wishes", "forwarded videos"],
    "accidental": ["blurry photos", "accidental photos", "pocket shots", "out of focus pictures",
                   "dark blurry pics", "photos of the floor"],
    "screen_photo": ["photos of my laptop screen", "pictures of the tv", "photos of screens",
                     "pictures of my monitor", "photos of the computer screen"],
}

CHAT = ["hello", "hey", "hey there", "hi there!", "good afternoon", "good night", "namaste", "yo",
        "thank you", "thanks a lot", "thx", "cool, thanks", "great job", "awesome", "nice", "ok",
        "okay thanks", "bye", "see you", "who are you?", "what are you?", "what is smriti?",
        "how do I use this?", "what can I ask you?", "how does face recognition work?",
        "do you need internet?", "is my data private?", "do you send my photos to a server?",
        "where are my photos stored?", "can you edit photos?", "how do I add a folder?",
        "how do I name a person?", "why are some faces wrong?", "tell me a joke", "how are you?",
        "what's new?", "can you speak hindi?", "what model are you?", "help", "I need help",
        "this is amazing", "you made a mistake", "never mind", "sorry", "cancel", "stop",
        "what's the weather today?", "set an alarm", "who made this app?", "is this open source?",
        "how much does it cost?", "can I trust you?", "what do you remember about me?"]


def load_test_vocab():
    """Every word the test sets use as a slot, and every test request."""
    vocab, requests = set(), set()
    for name in ("cases.jsonl", "cases_natural.jsonl", "cases_natural2.jsonl"):
        path = HERE / name
        if not path.exists():
            continue
        for line in path.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            case = json.loads(line)
            requests.add(" ".join(case["request"].lower().split()))
            plan = case["plan"]
            for k in ("place", "when", "what", "title"):
                if isinstance(plan.get(k), str):
                    vocab.add(plan[k].lower())
            for p in plan.get("people", []):
                vocab.add(p.lower())
    # Test-set people and things, also as single words inside longer slots.
    vocab |= {"amma", "nanna", "ravi", "asha", "priya", "kiran", "meera", "arjun", "sita", "raju",
              "goa", "pune", "hyderabad", "bern", "paris", "tokyo", "beach", "sunset", "dog",
              "cake", "snow", "mountain", "mountains", "temple", "waterfall", "street food",
              "fireworks", "family", "diwali"}
    return vocab, requests


def clean(words, banned):
    return [w for w in words if w.lower() not in banned
            and not any(b in w.lower().split() for b in banned if " " not in b)]


class Gen:
    def __init__(self, rnd, banned):
        self.r = rnd
        self.people = clean(PEOPLE + TITLED, banned)
        self.places = clean(PLACES, banned)
        self.things = clean(THINGS, banned)
        # Album names people actually use, many of them, so the model copies
        # whatever name it's given instead of only names it knows.
        names = list(ALBUM_NAMES)
        for p in self.people[:60]:
            names += [f"{p}'s Birthday", f"Best of {p}", f"{p} and Me", f"Baby {p}"]
        for pl in self.places[:60]:
            names += [f"{pl} {y}" for y in YEARS[::7]] + [f"{pl} Trip", f"Weekend in {pl}"]
        for t in self.things[:50]:
            names += [f"{t.title()}", f"{t.title()} Collection"]
        names += [f"Summer {y}" for y in YEARS[::3]] + [f"Christmas {y}" for y in YEARS[::4]]
        names += ["Favourites", "Throwbacks", "Us", "Wedding Day", "First Steps", "College", "Reunion",
                  "Honeymoon", "Housewarming", "Graduation Day", "New Home", "Ammamma's House"]
        self.albums = clean(names, banned)
        dates = YEARS + [f"{m} {y}" for m in MONTHS for y in YEARS[::3]]
        dates += [f"{s} {y}" for s in SEASONS for y in YEARS[::2]]
        dates += [f"{f} {y}" for f in FESTIVALS for y in YEARS[::4]]
        dates += [f"last {m}" for m in MONTHS] + ["last year", "this year", "last summer",
                                                  "last winter", "last month", "two years ago",
                                                  "the 90s", "the 2000s", "my childhood"]
        self.dates = clean(dates, banned)

    def pick(self, items, k=1):
        return self.r.sample(items, k)

    # ---- searches -------------------------------------------------------
    def search(self, lead=True):
        r = self.r
        slots = {}
        if r.random() < 0.65:
            slots["people"] = self.pick(self.people, r.choice([1, 1, 1, 2, 2, 3]))
        if r.random() < 0.4:
            slots["place"] = self.pick(self.places)[0]
        if r.random() < 0.4:
            slots["when"] = self.pick(self.dates)[0]
        if r.random() < (0.45 if slots else 0.9):
            slots["what"] = self.pick(self.things)[0]
        if not slots:
            slots["what"] = self.pick(self.things)[0]
        video = r.random() < 0.15
        text = self.phrase(slots, video, lead)
        plan = {"do": "search", **slots}
        if video:
            plan["media"] = "video"
        return text, plan

    def names(self, people):
        if len(people) == 1:
            return people[0]
        style = self.r.choice(["and", "comma", "space", "with", "amp"])
        if style == "and":
            return ", ".join(people[:-1]) + " and " + people[-1]
        if style == "comma":
            return ", ".join(people)
        if style == "space":
            return " ".join(people)
        if style == "amp":
            return " & ".join(people)
        return people[0] + " with " + " and ".join(people[1:])

    def phrase(self, s, video, lead=True):
        r = self.r
        noun = r.choice(["videos", "video", "clips"]) if video else r.choice(
            ["photos", "pics", "pictures", "photos", "shots", "images", ""])
        parts = []
        who = self.names(s["people"]) if "people" in s else None
        possessive = bool(who and noun and len(s["people"]) == 1 and r.random() < 0.2)
        what = s.get("what")
        if what and r.random() < 0.35:
            what_part = r.choice([f"at the {what}", f"with the {what}", f"with a {what}", f"of the {what}"])
        else:
            what_part = what
        lead = r.choice(["", "", "", "show ", "show me ", "find ", "pull up ", "can you show ",
                         "i want to see ", "where are the ", "any ", "open ", "need ", "get me ",
                         "pls show ", "look for "]) if lead else ""
        order = r.random()
        prep = bool(what_part and what_part.startswith(("at ", "with ", "of ")))
        if possessive:
            # "Ravi's photos ...": the name leads, right before the noun.
            parts = [who + "'s", noun] + ([what_part] if what_part else [])
        elif who and prep:
            parts = [who, noun, what_part] if order < 0.5 else [noun + " of" if noun else "", who, what_part]
        elif who and what_part:
            parts = [who, what_part, noun] if order < 0.5 else [what_part, noun, "with", who]
        elif who:
            parts = [who, noun] if order < 0.6 else [noun + (" of" if noun else ""), who]
        elif what_part and prep:
            parts = [noun, what_part]
        elif what_part:
            parts = [what_part, noun] if order < 0.7 else [noun + (" of" if noun else ""), what_part]
        else:
            parts = [noun]
        if "place" in s:
            parts += [r.choice(["in", "in", "at", "from", "from our trip to"]), s["place"]]
        if "when" in s:
            w = s["when"]
            joiner = r.choice(["from", "in", "", "during"]) if not w.startswith(("last", "this", "two", "the", "my")) else r.choice(["from", ""])
            parts += [joiner, w]
        if r.random() < 0.15 and len(parts) > 2 and not possessive:
            parts = parts[-2:] + parts[:-2]  # "in Kyoto with Mia"
        text = lead + " ".join(p for p in parts if p)
        return self.tail(text)

    def tail(self, text):
        r = self.r
        text = " ".join(text.split())
        if r.random() < 0.15:
            text += r.choice([" please", " pls", "?", " thanks", "!"])
        if text and r.random() < 0.4:
            text = text[0].upper() + text[1:]
        return text

    # ---- albums ---------------------------------------------------------
    def album(self):
        r = self.r
        text, plan = self.search(lead=False)
        body = text[0].lower() + text[1:]
        body = body.rstrip("?!").removesuffix(" please").removesuffix(" pls").removesuffix(" thanks")
        plan = {**plan, "do": "album"}
        named = r.random() < 0.45
        if named:
            name = self.pick(self.albums)[0]
            plan["title"] = name
            form = r.choice(["make an album called {n} with {b}", "create an album named {n} of {b}",
                             "new album {n} with {b}", "put {b} in a new album called {n}"])
            return self.tail(form.format(n=name, b=body)), plan
        form = r.choice(["make an album of {b}", "create an album with {b}", "album of {b}",
                         "an album with {b}", "turn {b} into an album", "save {b} as an album",
                         "put all {b} into a new album", "can you make an album from {b}",
                         "new album with {b}", "group {b} into an album"])
        return self.tail(form.format(b=body)), plan

    def add_to_album(self):
        r = self.r
        text, plan = self.search(lead=False)
        body = text[0].lower() + text[1:]
        body = body.rstrip("?!").removesuffix(" please").removesuffix(" pls").removesuffix(" thanks")
        name = self.pick(self.albums)[0]
        plan = {**plan, "do": "add_to_album", "title": name}
        form = r.choice(["add {b} to the {n} album", "put {b} into the {n} album",
                         "add {b} to {n}", "move {b} into the {n} album", "add {b} to my {n} album",
                         "{b} should go in the {n} album", "include {b} in the {n} album"])
        return self.tail(form.format(b=body, n=name)), plan

    # ---- junk -----------------------------------------------------------
    def cleanup(self):
        r = self.r
        plan = {"do": "cleanup"}
        if r.random() < 0.8:
            kind = r.choice(list(JUNK))
            plan["junk"] = kind
            what = r.choice(JUNK[kind])
            form = r.choice(["delete {w}", "get rid of the {w}", "remove {w}", "trash all {w}",
                             "clear out {w}", "throw away the {w}", "delete all my {w}", "bin the {w}",
                             "my gallery is full of {w}, remove them", "can you delete {w}"])
            text = form.format(w=what)
            if r.random() < 0.25:
                plan["when"] = self.pick(self.dates)[0]
                text += r.choice([" from ", " in "]) + plan["when"]
        else:
            text = r.choice(["clean up my photos", "remove the junk", "tidy up", "declutter my library",
                             "delete useless pictures", "free up some space", "clear the clutter",
                             "get rid of junk", "clean my gallery", "delete the bad photos"])
        return self.tail(text), plan

    def find_junk(self):
        r = self.r
        plan = {"do": "find_junk"}
        if r.random() < 0.8:
            kind = r.choice(list(JUNK))
            plan["junk"] = kind
            what = r.choice(JUNK[kind])
            form = r.choice(["show me my {w}", "find {w}", "do I have {w}?", "how many {w} are there",
                             "list the {w}", "are there any {w}?", "which photos are {w}?",
                             "where are my {w}", "find all {w}"])
            text = form.format(w=what)
        else:
            text = r.choice(["show the junk", "what can I delete?", "find junk photos",
                             "is there clutter in my library?", "show me what to clean up",
                             "which photos are useless?", "find the junk"])
        return self.tail(text), plan

    def chat(self):
        return self.tail(self.r.choice(CHAT)), {"do": "chat"}


def in_schema_order(plan, order):
    """The plan's keys in the schema's order. The app constrains answers with
    the schema's JSON grammar, which enforces that order; a model trained on
    another order fights the grammar mid-answer and garbles values."""
    return {k: plan[k] for k in order if k in plan}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=14000)
    ap.add_argument("--out", default="train-local.jsonl")
    ap.add_argument("--seed", type=int, default=5)
    args = ap.parse_args()
    banned, test_requests = load_test_vocab()
    gen = Gen(random.Random(args.seed), banned)
    spec = json.loads((HERE / "tools.json").read_text(encoding="utf-8"))["plan"]
    system = spec["system_prompt"]
    order = list(spec["schema"]["properties"])
    mix = [(gen.search, 0.5), (gen.album, 0.15), (gen.add_to_album, 0.08), (gen.cleanup, 0.11),
           (gen.find_junk, 0.08), (gen.chat, 0.08)]
    kinds = [k for k, _ in mix]
    weights = [w for _, w in mix]
    seen, rows = set(), []
    rnd = random.Random(args.seed + 1)
    while len(rows) < args.n:
        text, plan = rnd.choices(kinds, weights)[0]()
        if rnd.random() < 0.3:
            # People often type in lowercase; the plan copies what they typed.
            text = text.lower()
            plan = {k: (v.lower() if isinstance(v, str) and k != "do" and k != "junk" and k != "media"
                        else [x.lower() for x in v] if isinstance(v, list) else v)
                    for k, v in plan.items()}
        key = " ".join(text.lower().split())
        if not key or key in seen or key in test_requests:
            continue
        seen.add(key)
        rows.append({"messages": [{"role": "system", "content": system},
                                  {"role": "user", "content": text},
                                  {"role": "assistant",
                                   "content": json.dumps(in_schema_order(plan, order),
                                                         separators=(",", ":"))}]})
    Path(args.out).write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    print(f"{len(rows)} examples -> {args.out}")


if __name__ == "__main__":
    main()
