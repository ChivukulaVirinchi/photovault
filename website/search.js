// The photo search demo: say what you remember, and the photos like it come
// together. Until someone takes over, it remembers by itself.
(function () {
    const { PHOTOS, Wall, search, still } = window.smriti;
    const root = document.getElementById("search-card");
    const input = root.querySelector("input"), count = root.querySelector(".search-count"), wall = root.querySelector(".wall");
    const show = Wall(wall), tiles = [...wall.children], chips = [...root.querySelectorAll(".agent-chip")];
    const MEMORIES = [
        "lazy sunday",
        "the night the sky turned green",
        "peaceful morning",
        "the little one who wouldn't leave the beach",
        "old temple",
        "that cheese we dipped bread in",
        "in the snow",
        "waiting in the rain for the light to change",
        "something cute",
        "the mountain upside down in the lake",
        "city lights",
        "that yellow taxi, older than me",
    ];

    function run() {
        const text = input.value.trim(), found = text ? search(text) : PHOTOS, some = !!text && !!(found && found.length);
        chips.forEach((c) => c.classList.toggle("active", c.textContent === text));
        // The fewer there are, the larger they come.
        if (some) wall.dataset.few = Math.min(found.length, 5);
        else delete wall.dataset.few;
        show(some ? found : PHOTOS, some);
        if (some) for (const p of found) tiles[p.i].style.background = `url("./photos/${p.i}.webp") center / cover, ${tiles[p.i].dataset.small || (tiles[p.i].dataset.small = tiles[p.i].style.background)}`;
        count.textContent = !text ? PHOTOS.length + " photos"
            : !found ? "This page knows only some words. The app knows them all."
            : !some ? "Nothing here looks like that"
            : found.length === 1 ? "1 photo" : found.length + " photos, closest first";
    }

    let alone = true, seen = false, turn = 0, next = 0;
    const wait = (ms) => new Promise((done) => setTimeout(done, ms));
    async function remember() {
        const mine = ++turn, on = () => alone && seen && mine === turn;
        while (on()) {
            const text = MEMORIES[next++ % MEMORIES.length];
            for (let i = still ? text.length : 1; i <= text.length; i++) {
                input.value = text.slice(0, i);
                await wait(text[i - 1] === " " ? 75 : 38);
                if (!on()) return;
            }
            run();
            if (still) return;
            await wait(4000);
            if (!on()) return;
            input.value = "";
            run();
            await wait(1100);
        }
    }
    function take(text) {
        alone = false;
        input.value = text;
        run();
    }
    input.addEventListener("focus", () => alone && take(""));
    input.addEventListener("input", run);
    input.addEventListener("keydown", (e) => e.key === "Escape" && take(""));
    for (const c of chips) c.addEventListener("click", () => take(c.classList.contains("active") ? "" : c.textContent));
    run();
    new IntersectionObserver(
        ([e]) => {
            seen = e.isIntersecting;
            if (seen && alone) remember();
        },
        { threshold: 0.35 },
    ).observe(root);
})();
