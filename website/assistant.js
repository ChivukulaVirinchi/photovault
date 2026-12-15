// The Assistant demo: the photos of library.js and a request box that
// really works on it. Loaded by index.html when the section comes near.
(function () {
    const root = document.getElementById("agent-card");
    const { PHOTOS, Wall, search, date, still } = window.smriti;
    const $ = (name) => root.querySelector(".agent-" + name);
    const form = $("form"), input = $("input"), steps = $("steps");
    const tries = $("tries"), count = $("count"), bar = $("bar"), said = $("said");
    const put = Wall(root.querySelector(".wall"));

    const PLACES = {
        Alps: /\b(alps|alpine|switzerland|swiss|zermatt)\b/, Home: /\b(at home|home|bengaluru|bangalore)\b/,
        Italy: /\b(italy|italian|naples|venice)\b/, Turkey: /\b(turkey|istanbul|cappadocia)\b/,
        "New Zealand": /\bnew zealand\b/, Agra: /\b(agra|taj mahal)\b/, Mudumalai: /\bmudumalai\b/,
    };
    for (const p of PHOTOS) PLACES[p.place] ||= new RegExp("\\b" + p.place.toLowerCase() + "\\b");
    const MONTHS = "january february march april may june july august september october november december".split(" ");
    const SEASONS = { winter: [12, 1, 2], summer: [3, 4, 5, 6], monsoon: [7, 8, 9], autumn: [9, 10, 11] };
    const SAME = {
        mountain: "mountains", hills: "mountains", ate: "food", eat: "food", eating: "food", meals: "food", meal: "food",
        sunsets: "sunset", beaches: "beach", trains: "train", railway: "train", planes: "plane", flight: "plane",
        flights: "plane", dogs: "dog", animal: "animals", pets: "dog", temples: "temple", ocean: "sea", snowy: "snow",
        desserts: "dessert", sweet: "dessert", rainy: "rain", trams: "tram", boats: "boat", cats: "cat", lit: "lights", candle: "candles", flower: "flowers", children: "kids", icecream: "gelato", lakes: "lake", castles: "castle", dinners: "dinner", lamp: "lamps",
    };
    const KNOWN = new Set(PHOTOS.flatMap((p) => p.things));
    const LEAVE = new Set("album albums make create trip all every everything photos photo picture pictures we our took taken".split(" "));

    let found = PHOTOS, told = [], turn = 0;

    /** What a request asks for, as things to check a photo against. */
    function understand(text, from) {
        // "Animals but not dogs": what comes after is to be left out.
        const [yes, ...no] = text.toLowerCase().split(/\b(?:but not|not|without|except|no)\b/);
        const asks = [], month = (p) => +p.day.slice(5, 7);
        const things = (words) => [...new Set((words.match(/[a-z]+/g) || []).map((w) => SAME[w] || w).filter((w) => KNOWN.has(w)))];
        const places = Object.keys(PLACES).filter((p) => PLACES[p].test(yes));
        if (places.length) asks.push(["Place", places.join(" or "), (p) => places.includes(p.place)]);
        const years = yes.match(/\b20\d\d\b/g);
        if (years) asks.push(["When", years.join(" or "), (p) => years.includes(p.day.slice(0, 4))]);
        const m = MONTHS.findIndex((w) => new RegExp("\\b(in |every |last )?" + w + "\\b").test(yes));
        if (m >= 0) asks.push(["When", MONTHS[m], (p) => month(p) === m + 1]);
        const season = Object.keys(SEASONS).find((s) => yes.includes(s));
        if (season) asks.push(["When", season, (p) => SEASONS[season].includes(month(p))]);
        if (/\b(morning|mornings|early)\b/.test(yes)) asks.push(["Time", "before 9 am", (p) => p.clock > "04:00" && p.clock < "09:00"]);
        if (/\b(evening|evenings)\b/.test(yes)) asks.push(["Time", "evening", (p) => p.clock >= "17:00" && p.clock < "21:30"]);
        const seen = things(yes).filter((t) => t !== season), either = /\bor\b/.test(yes) && seen.length > 1;
        if (either) asks.push(["In the photo", seen.join(" or "), (p) => seen.some((t) => p.things.includes(t))]);
        else for (const t of seen) asks.push(["In the photo", t, (p) => p.things.includes(t)]);
        for (const t of things(no.join(" "))) asks.push(["Leave out", t, (p) => !p.things.includes(t)]);
        // Anything else: whatever looks most like the words.
        if (!asks.length) {
            const words = yes.split(" ").filter((w) => !LEAVE.has(w)).join(" "), like = search(words);
            if (like && like.length) asks.push(["Looks like", words.trim(), (p) => like.includes(p)]);
        }
        if (/\blast day\b/.test(yes)) {
            const day = from.filter((p) => asks.every((a) => a[2](p))).map((p) => p.day).sort().pop();
            if (day) asks.push(["When", date(day, { day: "numeric", month: "long", year: "numeric" }), (p) => p.day === day]);
        }
        return asks;
    }

    const wait = (ms) => new Promise((done) => setTimeout(done, still ? 0 : ms));
    const plural = (n) => n + (n === 1 ? " photo" : " photos");

    function show(photos, together) {
        put(photos, together);
        count.textContent = photos.length === PHOTOS.length ? plural(PHOTOS.length) : photos.length + " of " + plural(PHOTOS.length);
    }

    function step(kind, value, left) {
        const li = document.createElement("li");
        const [k, v, n] = ["span", "strong", "em"].map((t) => li.appendChild(document.createElement(t)));
        k.textContent = kind;
        v.textContent = value;
        n.textContent = left;
        steps.append(li);
    }

    function offer(list) {
        tries.replaceChildren(...list.map((text) => {
            const b = document.createElement("button");
            b.type = "button";
            b.className = "agent-chip";
            b.textContent = text;
            b.addEventListener("click", () => ask(text));
            return b;
        }));
    }
    const FIRST = [
        "An album of our Alps trip, just the mountains",
        "Sunsets in Goa",
        "Everything we ate in 2023",
        "Animals, but not dogs",
        "Early mornings",
        "Trains or trams",
        "Somewhere peaceful",
    ];

    async function ask(text) {
        const mine = ++turn;
        const on = () => mine === turn;
        const more = told.length && /^(only|just|now|and|without|not|no|make (that|it|this))\b/i.test(text);
        const from = more ? found : PHOTOS;
        const asks = understand(text, from);
        const album = /\balbum\b/i.test(text);
        input.value = "";
        said.textContent = text;
        root.classList.add("asked");
        bar.hidden = true;
        offer([]);
        if (!more) {
            steps.replaceChildren();
            told = [];
            show(PHOTOS, false);
            await wait(500);
        } else show(from, false);
        if (!on()) return;
        if (!asks.length && !(more && album)) {
            step("Not sure", "Try a place, a date, or something in the photo", "");
            return offer(FIRST);
        }
        let left = from;
        for (const [kind, value, test] of asks) {
            left = left.filter(test);
            step(kind, value, plural(left.length));
            show(left, false);
            await wait(950);
            if (!on()) return;
        }
        if (!left.length) {
            step("Nothing", "No photo here is all of that", "");
            told = [];
            return offer(FIRST);
        }
        found = left;
        told.push(...asks.filter((a) => a[0] !== "Leave out").map((a) => a[1]));
        show(left, true);
        await wait(500);
        if (on()) propose(left, album);
    }

    function propose(photos, album) {
        const name = told.filter((t) => t).map((t) => t[0].toUpperCase() + t.slice(1)).join(" · ");
        const next = [];
        if (!album) next.push("Make that an album");
        if (new Set(photos.map((p) => p.day)).size > 1) next.push("Only the last day");
        const places = [...new Set(photos.map((p) => p.place))];
        if (places.length > 1) next.push("Only " + places.find((p) => p !== "Home"));
        offer([...next, "Start again"]);
        tries.lastChild.onclick = null;
        tries.lastChild.replaceWith(Object.assign(document.createElement("button"), {
            type: "button", className: "agent-chip quiet", textContent: "Start again", onclick: reset,
        }));
        bar.hidden = !album;
        bar.classList.remove("saved");
        $("name").textContent = name;
        $("note").textContent = "New album · " + plural(photos.length);
    }

    function reset() {
        turn++;
        found = PHOTOS;
        told = [];
        steps.replaceChildren();
        root.classList.remove("asked");
        bar.hidden = true;
        show(PHOTOS, false);
        offer(FIRST);
    }

    $("create").addEventListener("click", () => {
        bar.classList.add("saved");
        $("note").textContent = "Saved in Albums. No photo was moved or uploaded.";
        offer([]);
        tries.append(Object.assign(document.createElement("button"), {
            type: "button", className: "agent-chip quiet", textContent: "Ask something else", onclick: reset,
        }));
    });
    $("cancel").addEventListener("click", reset);
    form.addEventListener("submit", (e) => {
        e.preventDefault();
        const text = input.value.trim();
        if (text) ask(text);
    });
    reset();
})();
