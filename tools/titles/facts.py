"""Made-up moments for training the title writer.

A *moment* is what Smriti knows about a set of photos (see
`src/services/title_facts.rs`, which builds the same thing from a real
library). These are random, so nothing from anyone's library is ever sent
anywhere: real-sounding cities and first names stand in, and are turned into
slots ({PLACE}, {PERSON_1} ...) in the titles afterwards.

`serialize` is the model's input format and must match the Rust side exactly.
"""

import random

KINDS = [
    "day_out", "trip", "gathering", "on_this_day", "month_back",
    "person_story", "together", "birthday", "year", "place_story", "week_back",
]

TONES = ["plain", "warm", "playful", "wistful", "poetic"]

DAYPARTS = ["early morning", "morning", "afternoon", "evening", "night"]
SEASONS = ["spring", "summer", "monsoon", "autumn", "winter"]
MONTHS = ["January", "February", "March", "April", "May", "June", "July",
          "August", "September", "October", "November", "December"]
WEEKDAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]

# What the photos can show (src/services/concepts.rs: same keys, in order).
THINGS = [
    "beach", "sea", "waves", "sand", "mountains", "snow", "hills", "valley", "waterfall",
    "river", "lake", "forest", "desert", "fields", "garden", "park", "flowers", "trees",
    "sunrise", "sunset", "stars", "moon", "clouds", "rain", "mist", "rainbow",
    "city lights", "skyline", "old streets", "market", "street food", "cafe", "restaurant",
    "home cooking", "feast", "cake", "candles", "balloons", "gifts", "sweets", "tea", "coffee",
    "ice cream", "temple", "church", "mosque", "monument", "museum", "palace", "fort",
    "bridge", "harbour", "boats", "train", "railway station", "airport", "airplane window",
    "road", "car", "bikes", "bus", "campfire", "tent", "picnic", "swimming pool",
    "wedding", "bride and groom", "festival lights", "fireworks", "rangoli", "lamps",
    "colours", "dancing", "music", "concert", "stage", "graduation", "classroom", "office",
    "sports", "cricket", "football", "running", "cycling", "hiking", "yoga", "games",
    "baby", "kids playing", "grandparents", "family together", "friends together",
    "selfie", "group photo", "crowd", "dog", "cat", "birds", "elephant", "horse", "zoo", "aquarium",
    "books", "art", "painting", "shopping", "night out", "party", "laughter", "hugs",
    "quiet moment", "window light", "reflections", "umbrella", "puddles", "bonfire",
]

# Things that happen together: a moment draws mostly from one of these.
THEMES = [
    ["beach", "sea", "waves", "sand", "sunset", "boats", "ice cream", "laughter"],
    ["mountains", "snow", "hills", "valley", "mist", "clouds", "tea", "hiking", "road"],
    ["waterfall", "river", "forest", "trees", "picnic", "hiking", "birds"],
    ["cake", "candles", "balloons", "gifts", "party", "kids playing", "family together", "laughter"],
    ["wedding", "bride and groom", "dancing", "music", "family together", "feast", "lamps"],
    ["festival lights", "lamps", "rangoli", "fireworks", "sweets", "family together", "colours"],
    ["temple", "lamps", "flowers", "grandparents", "family together", "quiet moment"],
    ["church", "mosque", "monument", "old streets", "market", "palace", "fort", "museum"],
    ["city lights", "skyline", "night out", "restaurant", "friends together", "music", "bridge"],
    ["market", "street food", "old streets", "shopping", "coffee", "cafe", "tea"],
    ["train", "railway station", "airplane window", "airport", "road", "car", "bus", "bikes"],
    ["rain", "umbrella", "puddles", "window light", "tea", "clouds", "quiet moment"],
    ["concert", "stage", "music", "crowd", "dancing", "night out"],
    ["graduation", "classroom", "friends together", "group photo", "selfie", "hugs"],
    ["cricket", "football", "sports", "running", "cycling", "games", "friends together"],
    ["baby", "grandparents", "family together", "home cooking", "hugs", "window light"],
    ["dog", "cat", "park", "garden", "flowers", "kids playing"],
    ["zoo", "elephant", "birds", "aquarium", "kids playing", "ice cream"],
    ["campfire", "tent", "stars", "moon", "bonfire", "friends together"],
    ["sunrise", "mist", "lake", "reflections", "quiet moment", "coffee"],
    ["desert", "sand", "stars", "horse", "sunset"],
    ["books", "art", "painting", "museum", "cafe", "quiet moment"],
    ["feast", "home cooking", "sweets", "family together", "laughter", "grandparents"],
    ["swimming pool", "kids playing", "ice cream", "laughter", "sunset"],
]

CITIES = [
    ("Goa", "India"), ("Jaipur", "India"), ("Kochi", "India"), ("Shimla", "India"),
    ("Mysuru", "India"), ("Pune", "India"), ("Udaipur", "India"), ("Darjeeling", "India"),
    ("Varanasi", "India"), ("Pondicherry", "India"), ("Manali", "India"), ("Hampi", "India"),
    ("Munnar", "India"), ("Rishikesh", "India"), ("Leh", "India"), ("Ooty", "India"),
    ("Kyoto", "Japan"), ("Osaka", "Japan"), ("Seoul", "South Korea"), ("Bangkok", "Thailand"),
    ("Chiang Mai", "Thailand"), ("Hanoi", "Vietnam"), ("Bali", "Indonesia"), ("Singapore", "Singapore"),
    ("Kathmandu", "Nepal"), ("Colombo", "Sri Lanka"), ("Dubai", "United Arab Emirates"),
    ("Istanbul", "Turkey"), ("Athens", "Greece"), ("Rome", "Italy"), ("Florence", "Italy"),
    ("Lisbon", "Portugal"), ("Porto", "Portugal"), ("Barcelona", "Spain"), ("Seville", "Spain"),
    ("Paris", "France"), ("Nice", "France"), ("Amsterdam", "Netherlands"), ("Prague", "Czechia"),
    ("Vienna", "Austria"), ("Zurich", "Switzerland"), ("Interlaken", "Switzerland"),
    ("Edinburgh", "United Kingdom"), ("London", "United Kingdom"), ("Dublin", "Ireland"),
    ("Reykjavik", "Iceland"), ("Oslo", "Norway"), ("Copenhagen", "Denmark"), ("Berlin", "Germany"),
    ("Munich", "Germany"), ("Budapest", "Hungary"), ("Cairo", "Egypt"), ("Marrakesh", "Morocco"),
    ("Cape Town", "South Africa"), ("Nairobi", "Kenya"), ("Zanzibar", "Tanzania"),
    ("New York", "United States"), ("San Francisco", "United States"), ("Chicago", "United States"),
    ("Austin", "United States"), ("Seattle", "United States"), ("Honolulu", "United States"),
    ("Toronto", "Canada"), ("Vancouver", "Canada"), ("Banff", "Canada"), ("Mexico City", "Mexico"),
    ("Cusco", "Peru"), ("Buenos Aires", "Argentina"), ("Rio de Janeiro", "Brazil"),
    ("Sydney", "Australia"), ("Melbourne", "Australia"), ("Queenstown", "New Zealand"),
    ("Hyderabad", "India"), ("Chennai", "India"), ("Kolkata", "India"), ("Bengaluru", "India"),
    ("Ahmedabad", "India"), ("Lucknow", "India"), ("Amritsar", "India"), ("Visakhapatnam", "India"),
]

NAMES = [
    "Asha", "Ravi", "Meera", "Arjun", "Priya", "Kabir", "Ananya", "Vikram", "Lakshmi", "Rohan",
    "Sara", "Tom", "Emma", "Leo", "Mia", "Noah", "Yuki", "Kenji", "Lina", "Omar", "Fatima",
    "Diego", "Lucia", "Chen", "Mei", "Ivan", "Olga", "Amara", "Kofi", "Zoe", "Sam", "Nina",
    "Dev", "Isha", "Aditya", "Neha", "Karthik", "Divya", "Rahul", "Sneha", "Amma", "Nani",
]


SOUTHERN = {"Australia", "New Zealand", "Argentina", "Brazil", "South Africa", "Peru"}
MONSOON = {"India", "Nepal", "Sri Lanka", "Thailand", "Vietnam"}


def season(month: int, country: str | None) -> str:
    """The season a month (0 = January) falls in where the photos were taken."""
    if country in MONSOON and 5 <= month <= 8:
        return "monsoon"
    if country in SOUTHERN:
        month = (month + 6) % 12
    return ["winter", "winter", "spring", "spring", "spring", "summer", "summer", "summer",
            "autumn", "autumn", "autumn", "winter"][month]


def moment(rng: random.Random) -> dict:
    """A random, plausible moment."""
    kind = rng.choice(KINDS)
    m: dict = {"kind": kind}
    city, country = rng.choice(CITIES)
    away = rng.random() < (0.85 if kind in ("trip", "place_story") else 0.45)
    if kind in ("trip", "place_story") or rng.random() < 0.75:
        m["place"] = city
        m["country"] = country
        if not away:
            m["at_home"] = True
        elif rng.random() < 0.3:
            m["first_visit"] = True
        elif rng.random() < 0.25:
            m["back_after_years"] = rng.choice([2, 3, 4, 5, 7, 10])
        if away and rng.random() < 0.3:
            m["abroad"] = True
    if kind in ("day_out", "gathering", "birthday", "on_this_day", "week_back"):
        m["daypart"] = rng.choice(DAYPARTS)
        m["weekday"] = rng.choice(WEEKDAYS)
    if kind == "trip":
        m["days"] = rng.choice([2, 2, 3, 3, 4, 5, 6, 7, 10, 14])
    month = rng.randrange(12)
    m["month"] = MONTHS[month]
    m["season"] = season(month, m.get("country"))
    if kind in ("on_this_day", "month_back", "week_back", "person_story", "together", "place_story"):
        m["years_ago"] = rng.choice([1, 2, 3, 4, 5, 6, 8, 10, 12, 15])
    if kind in ("person_story", "together", "place_story", "year"):
        m["span_years"] = rng.choice([3, 4, 5, 6, 8, 10, 12])
    # People: named ones, whether "you" is there, how many in all.
    people_n = {"person_story": 1, "together": 2, "birthday": 1}.get(kind)
    if people_n is None:
        people_n = rng.choice([0, 0, 0, 1, 1, 2, 3])
    names = rng.sample(NAMES, people_n)
    if kind == "together" and rng.random() < 0.4:
        m["you"] = True
        names = names[:1]
    elif rng.random() < 0.2 and kind not in ("person_story", "birthday"):
        m["you"] = True
    if kind == "birthday" and rng.random() < 0.25:
        m["you"] = True
        names = []
    if names:
        m["people"] = names
    m["group"] = rng.choice(
        ["alone", "two", "small group", "family", "big group", "crowd"]
        if kind != "together" else ["two"]
    )
    theme = rng.choice(THEMES)
    k = rng.choice([1, 2, 2, 3, 3])
    things = rng.sample(theme, min(k, len(theme)))
    if rng.random() < 0.2:
        extra = rng.choice(THINGS)
        if extra not in things:
            things.append(extra)
    m["things"] = things
    if kind == "birthday" and "cake" not in m["things"] and rng.random() < 0.6:
        m["things"][0] = "cake"
    if rng.random() < 0.15:
        m["first_time"] = rng.choice(["first snow", "first flight", "first trip together",
                                      "first day at school", "first time abroad"])
    m["photos"] = rng.choice([4, 6, 8, 12, 18, 25, 40, 60, 120])
    return m


def serialize(m: dict, tone: str) -> str:
    """The model's input: fixed field order, slots in place of names."""
    parts = [f"kind={m['kind']}", f"tone={tone}"]
    if "place" in m:
        parts.append("place={PLACE}")
        parts.append("country={COUNTRY}")
    for flag in ("at_home", "abroad", "first_visit", "you"):
        if m.get(flag):
            parts.append(flag)
    for key in ("back_after_years", "days", "years_ago", "span_years"):
        if key in m:
            parts.append(f"{key}={m[key]}")
    for key in ("daypart", "weekday", "season", "month", "group", "first_time"):
        if key in m:
            parts.append(f"{key}={m[key]}")
    if m.get("people"):
        parts.append("people=" + ",".join(f"{{PERSON_{i + 1}}}" for i in range(len(m["people"]))))
    parts.append("things=" + ",".join(m["things"]))
    return " | ".join(parts)


def describe(m: dict) -> str:
    """The moment in plain words, real names in, for the example writer."""
    bits = [f"kind: {m['kind']}"]
    if "place" in m:
        bits.append(f"place: {m['place']}, {m['country']}")
    for flag in ("at_home", "abroad", "first_visit", "you"):
        if m.get(flag):
            bits.append({"at_home": "this is where they live",
                         "abroad": "in another country",
                         "first_visit": "first time here",
                         "you": "the viewer (you) is in the photos"}[flag])
    for key in ("back_after_years", "days", "years_ago", "span_years", "daypart",
                "weekday", "season", "month", "group", "first_time", "photos"):
        if key in m:
            bits.append(f"{key}: {m[key]}")
    if m.get("people"):
        bits.append("named people: " + ", ".join(m["people"]))
    bits.append("the photos show: " + ", ".join(m["things"]))
    return "; ".join(bits)
