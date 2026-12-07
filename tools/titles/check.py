"""Keep only titles true to their moment, with names turned into slots.

A title is dropped when it names a thing the photos don't show, a place,
person, month, weekday, season or part of the day that isn't in the moment,
a number that doesn't match, or a stock phrase; or when it is too long.
"""

import re

from facts import CITIES, DAYPARTS, MONTHS, NAMES, SEASONS, THINGS, WEEKDAYS

STOCK = ["memories", "memory", "adventure", "unforgettable", "journey", "moments",
         "vibes", "wanderlust", "good times", "to remember", "through the years", "snapshot"]
NUMBERS = {"one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7,
           "eight": 8, "nine": 9, "ten": 10, "eleven": 11, "twelve": 12, "fourteen": 14,
           "fifteen": 15, "twenty": 20, "forty": 40, "sixty": 60, "hundred": 100}
# Words that would claim a fact; each maps to the facts that allow it.
CLAIMS = {
    "rain": ["rain", "puddles", "umbrella", "monsoon"], "rainy": ["rain", "monsoon", "puddles"],
    "snow": ["snow", "first snow"], "snowy": ["snow"], "sea": ["sea", "beach", "waves", "harbour"],
    "ocean": ["sea", "beach", "waves"], "beach": ["beach", "sand", "sea"], "mountain": ["mountains"],
    "mountains": ["mountains"], "hills": ["hills", "mountains"], "river": ["river"], "lake": ["lake"],
    "cake": ["cake"], "candles": ["candles", "cake"], "birthday": ["birthday"], "wedding": ["wedding", "bride and groom"],
    "train": ["train", "railway station"], "flight": ["airport", "airplane window", "first flight"],
    "plane": ["airport", "airplane window", "first flight"], "dog": ["dog"], "cat": ["cat"],
    "coffee": ["coffee", "cafe"], "tea": ["tea"], "chai": ["tea"], "school": ["classroom", "first day at school"],
    "office": ["office"], "concert": ["concert", "music", "stage"], "festival": ["festival lights", "rangoli", "lamps", "fireworks"],
    "diwali": [], "christmas": [], "holi": [], "eid": [], "new year": [],
    "baby": ["baby"], "grandma": ["grandparents"], "grandpa": ["grandparents"], "grandparents": ["grandparents"],
    "mom": [], "mum": [], "dad": [], "mother": [], "father": [], "sister": [], "brother": [],
    "wife": [], "husband": [], "girlfriend": [], "boyfriend": [], "son": [], "daughter": [],
    "stars": ["stars"], "moon": ["moon"], "sunset": ["sunset"], "sunrise": ["sunrise"], "dawn": ["sunrise", "early morning"],
    "fireworks": ["fireworks"], "picnic": ["picnic"], "campfire": ["campfire", "bonfire"],
}


def _has(text: str, phrase: str) -> bool:
    return re.search(r"(?<![\w-])" + re.escape(phrase.lower()) + r"(?![\w-])", text) is not None


def slotted(title: str, m: dict) -> str | None:
    """The title with its names and places as slots, or None if it isn't true to `m`."""
    t = " ".join(title.strip().rstrip(".").split())
    low = t.lower()
    words = low.split()
    if not 2 <= len(words) <= 9 or any(c in t for c in '!#"“”') or "{" in t:
        return None
    if any(_has(low, s) for s in STOCK):
        return None
    # Smriti speaks to the user: never "I"; "we" only when they're in it.
    if any(w in ("i", "i'm", "me", "my", "mine") for w in re.findall(r"[\w']+", low)):
        return None
    if not m.get("you") and any(w in ("we", "our", "us", "we're") for w in re.findall(r"[\w']+", low)):
        return None
    things = set(m["things"]) | {m.get("first_time", "")} | ({"birthday"} if m["kind"] == "birthday" else set())
    for thing in THINGS:
        if thing not in things and _has(low, thing):
            return None
    for word, allowed in CLAIMS.items():
        if _has(low, word) and not (things | {m.get("season", ""), m.get("daypart", "")}) & set(allowed):
            return None
    for name in NAMES:
        if name not in m.get("people", []) and _has(low, name):
            return None
    for city, country in CITIES:
        for p in (city, country):
            if p not in (m.get("place"), m.get("country")) and _has(low, p):
                return None
    for group, key in ((MONTHS, "month"), (WEEKDAYS, "weekday"), (SEASONS, "season")):
        for w in group:
            if w.lower() != str(m.get(key, "")).lower() and _has(low, w):
                return None
    for part in ("morning", "afternoon", "evening", "night", "tonight"):
        if _has(low, part) and part not in str(m.get("daypart", "")) and not (part == "night" and "night out" in things):
            return None
    allowed_numbers = {m.get(k) for k in ("days", "years_ago", "span_years", "back_after_years", "photos")}
    for w in words:
        w = w.strip(",.:;'’s")
        n = NUMBERS.get(w)
        if n is None and w.isdigit():
            n = int(w)
        if n is not None and n not in allowed_numbers and not (n == 1 and w == "one"):
            return None
    # Names and places become slots.
    for i, name in enumerate(m.get("people", [])):
        t = re.sub(r"(?<![\w-])" + re.escape(name) + r"(?![\w-])", f"{{PERSON_{i + 1}}}", t)
    if m.get("place"):
        t = re.sub(r"(?<![\w-])" + re.escape(m["place"]) + r"(?![\w-])", "{PLACE}", t)
    if m.get("country"):
        t = re.sub(r"(?<![\w-])" + re.escape(m["country"]) + r"(?![\w-])", "{COUNTRY}", t)
    return t
