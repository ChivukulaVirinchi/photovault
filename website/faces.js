// The people demo: fifteen drawn family photos. Find the faces, name someone
// once, and the name is on every photo they are in.
(function () {
    const root = document.getElementById("people-card");
    const wall = root.querySelector(".people-photos"), row = root.querySelector(".people-row");
    const find = root.querySelector(".people-find"), status = root.querySelector(".people-status");
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;

    // `known` are named for you; the other two are for whoever is looking.
    const PEOPLE = {
        amma: { known: "Amma", skin: "#c98f65", hair: "#2a1a14", top: "#c2415b", trim: "#f0b84a", shape: [0.96, 1.03] },
        nanna: { known: "Nanna", skin: "#b97d54", hair: "#231815", top: "#3f6ea3", trim: "#e9eef5", shape: [1.08, 1] },
        ammamma: { known: "Ammamma", skin: "#d0996f", hair: "#d9d6d2", top: "#2f8f7d", trim: "#f2d48b", shape: [1.04, 0.97] },
        tata: { known: "Tata", skin: "#c08a61", hair: "#e6e3df", top: "#e9e2d2", trim: "#b98a4a", shape: [0.94, 1.06] },
        akka: { skin: "#d29b70", hair: "#2a1a14", top: "#f2a33c", trim: "#fff2d8", size: 0.82, shape: [1.05, 0.97] },
        anna: { skin: "#c48a60", hair: "#1f1512", top: "#5a7d4f", trim: "#dfe8d5", shape: [0.95, 1.05] },
    };
    const DARK = "#3a231a", LIP = "#8c2f35";
    const line = (d, w = 2, c = DARK) => `<path d="${d}" stroke="${c}" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round" fill="none"/>`;

    const EYES = {
        open: `<circle cx="-7.5" cy="-2" r="2.3" fill="${DARK}"/><circle cx="7.5" cy="-2" r="2.3" fill="${DARK}"/><circle cx="-6.7" cy="-2.8" r=".8" fill="#fff"/><circle cx="8.3" cy="-2.8" r=".8" fill="#fff"/>`,
        wide: `<circle cx="-7.5" cy="-2" r="4" fill="#fff"/><circle cx="7.5" cy="-2" r="4" fill="#fff"/><circle cx="-7.5" cy="-2" r="2.2" fill="${DARK}"/><circle cx="7.5" cy="-2" r="2.2" fill="${DARK}"/>`,
        merry: line("M-11.5-1Q-7.5-6-3.5-1M3.5-1Q7.5-6 11.5-1"),
        shut: line("M-11.5-2.5Q-7.5 1-3.5-2.5M3.5-2.5Q7.5 1 11.5-2.5"),
        down: line("M-11.5-2Q-7.5 .6-3.5-2M3.5-2Q7.5 .6 11.5-2") + line("M-10.5-.6l-1 1.8M-7.5 0v2M10.5-.6l1 1.8M7.5 0v2", 1.1),
        squeeze: line("M-11-5-5-2-11 1M11-5 5-2 11 1"),
        wink: `<circle cx="-7.5" cy="-2" r="2.3" fill="${DARK}"/><circle cx="-6.7" cy="-2.8" r=".8" fill="#fff"/>` + line("M3.5-1.5Q7.5-5 11.5-1.5"),
        shades: line("M-15-5H15", 2.4, "#1d1d22") + `<rect x="-14.5" y="-6.5" width="13" height="9.5" rx="4" fill="#1d1d22"/><rect x="1.5" y="-6.5" width="13" height="9.5" rx="4" fill="#1d1d22"/><path d="M-12-4-8 0M4-4 8 0" stroke="#fff" opacity=".5"/>`,
    };
    const BROWS = {
        calm: "M-11.5-8.5Q-7.5-11-4-9M4-9Q7.5-11 11.5-8.5",
        up: "M-12-11Q-7.5-14.5-4-12M4-12Q7.5-14.5 12-11",
        worried: "M-12-8Q-8-10-4-12.5M4-12.5Q8-10 12-8",
        firm: "M-12-10.5-4-8.6M4-8.6 12-10.5",
    };
    const teeth = `<path d="M-7.3 7.1Q0 9.3 7.3 7.1 6.8 10.4 0 10.6-6.8 10.4-7.3 7.1Z" fill="#fff"/>`;
    const open = (y) => `<path d="M-8.5 6.5Q0 9 8.5 6.5 7 ${y} 0 ${y}-7 ${y}-8.5 6.5Z" fill="${LIP}"/>`;
    const MOUTHS = {
        smile: open(14) + teeth,
        laugh: open(18.5) + teeth + `<ellipse cx="0" cy="15.6" rx="4" ry="2" fill="#d9707a"/>`,
        soft: line("M-6 9.5Q0 13 6 9.5", 2, LIP),
        smirk: line("M-5 11Q2 12 7 8", 2, LIP),
        flat: line("M-5 10.5H5", 2, LIP),
        wow: `<ellipse cx="0" cy="12" rx="4" ry="5" fill="${LIP}"/>`,
        yawn: `<ellipse cx="0" cy="12" rx="6" ry="7.5" fill="${LIP}"/><ellipse cx="0" cy="16.5" rx="3.6" ry="2" fill="#d9707a"/>`,
        blow: `<circle cx="0" cy="11" r="2.4" fill="${LIP}"/>`,
        brr: `<rect x="-7.5" y="7.5" width="15" height="6" rx="2.6" fill="#fff" stroke="${LIP}" stroke-width="1.4"/><path d="M-3.8 8v5M0 8v5M3.8 8v5M-7 10.5H7" stroke="${LIP}" stroke-width=".7"/>`,
        tongue: open(13.5) + teeth + `<path d="M-3.6 11.5H3.6V16Q3.6 19 0 19T-3.6 16Z" fill="#e8808a"/>`,
        cry: `<path d="M-8 15Q-7 7.5 0 7.5T8 15Q0 11.5-8 15Z" fill="${LIP}"/>`,
        full: line("M-3 11Q0 9.6 3 11", 2, LIP),
        cheer: `<path d="M-9 6Q0 8 9 6 9 20 0 20T-9 6Z" fill="${LIP}"/><path d="M-7.8 6.6Q0 8.6 7.8 6.6L7 9.6H-7Z" fill="#fff"/>`,
    };
    // A look is eyes, brows and mouth.
    const LOOKS = {
        smile: ["open", "calm", "smile"], laugh: ["merry", "up", "laugh"], soft: ["open", "calm", "soft"], shy: ["down", "worried", "soft"],
        solemn: ["open", "firm", "flat"], wow: ["wide", "up", "wow"], asleep: ["shut", "calm", "blow"], yawn: ["squeeze", "worried", "yawn"],
        blow: ["down", "up", "blow"], brr: ["squeeze", "worried", "brr"], tongue: ["squeeze", "up", "tongue"], cry: ["squeeze", "worried", "cry"],
        wink: ["wink", "up", "smile"], reading: ["down", "calm", "soft"], cheer: ["merry", "up", "cheer"], smirk: ["open", "calm", "smirk"],
        sneaky: ["wide", "up", "full"], moved: ["merry", "worried", "soft"], cool: ["shades", "calm", "smirk"], fed: ["merry", "calm", "full"],
    };

    const HAIR = {
        back: {
            amma: (h) => `<path d="M-19-4C-22-28 22-28 19-4 22 14 21 30 17 40H-17C-21 30-22 14-19-4Z" fill="${h}"/>`,
            ammamma: (h) => `<circle cx="0" cy="-23" r="8" fill="${h}"/><path d="M-18-2C-20-27 20-27 18-2Z" fill="${h}"/>`,
            akka: (h) => `<path d="M-17-6Q-31 2-26 22M17-6Q31 2 26 22" stroke="${h}" stroke-width="8" stroke-linecap="round" fill="none"/><circle cx="-26" cy="22" r="3.4" fill="#e5484d"/><circle cx="26" cy="22" r="3.4" fill="#e5484d"/><path d="M-18 0C-20-28 20-28 18 0Z" fill="${h}"/>`,
        },
        front: {
            amma: "M-18 2C-20-26 0-23 0-20 0-23 20-26 18 2 16-9 8-14 0-19-8-14-16-9-18 2Z",
            nanna: "M-18-1C-21-27 21-29 18-1 17-8 14-12 11-13-2-10-8-13-12-14-16-11-17-7-18-1Z",
            ammamma: "M-18 1C-19-24 0-22 0-19 0-22 19-24 18 1 15-9 8-13 0-18-8-13-15-9-18 1Z",
            tata: "M-18 3C-22-7-19-13-15-14-16-8-16-3-18 3ZM18 3C22-7 19-13 15-14 16-8 16-3 18 3Z",
            akka: "M-18 1C-20-26 20-26 18 1 17-5 15-8 12-9 4-6-4-6-12-9-15-8-17-5-18 1Z",
            anna: "M-19 0C-25-14-17-25-8-24-3-31 10-29 12-24 22-23 23-9 19 0 18-7 15-11 12-12 6-8-2-13-9-11-14-11-17-7-19 0Z",
        },
    };
    const WEARS = {
        party: `<path d="M-11-17 2-45 13-16Q1-11-11-17Z" fill="#e5484d"/><path d="M-7-26 10-24M-3-35 6-34" stroke="#ffd166" stroke-width="3"/><circle cx="2" cy="-46" r="4" fill="#ffd166"/>`,
        wool: `<path d="M-19-7C-21-33 21-33 19-7Z" fill="#c2415b"/><rect x="-20.5" y="-12" width="41" height="8" rx="4" fill="#fff2d8"/><circle cx="0" cy="-30" r="5" fill="#fff2d8"/>`,
        wool2: `<path d="M-19-7C-21-31 21-31 19-7Z" fill="#37538a"/><rect x="-20.5" y="-13" width="41" height="9" rx="4" fill="#2a3f6b"/>`,
        grad: `<path d="M-17-9C-17-20 17-20 17-9L15-15H-15Z" fill="#23262d"/><path d="M0-31 27-21 0-11-27-21Z" fill="#2f333d"/><path d="M0-21 20-17V-3" stroke="#f0b84a" stroke-width="1.8" fill="none"/><circle cx="20" cy="-2" r="2.4" fill="#f0b84a"/>`,
        garland: `<path d="M-21 30Q0 62 21 30" stroke="#f28c28" stroke-width="7" stroke-dasharray="1 7" stroke-linecap="round" fill="none"/><path d="M-21 30Q0 62 21 30" stroke="#fff6e0" stroke-width="4" stroke-dasharray="1 14" stroke-linecap="round" fill="none"/>`,
        colour: `<g opacity=".74"><ellipse cx="-11" cy="7" rx="7" ry="5" fill="#e0358b"/><ellipse cx="10" cy="-11" rx="8" ry="4.5" fill="#f5c518"/><ellipse cx="13" cy="9" rx="5" ry="6" fill="#2aa7a0"/><ellipse cx="-8" cy="46" rx="12" ry="8" fill="#7d4fc4"/><ellipse cx="14" cy="52" rx="10" ry="7" fill="#e0358b"/></g>`,
        colour2: `<g opacity=".74"><ellipse cx="9" cy="5" rx="8" ry="6" fill="#f5c518"/><ellipse cx="-12" cy="-8" rx="6" ry="7" fill="#2aa7a0"/><ellipse cx="4" cy="48" rx="15" ry="8" fill="#e0358b"/><circle cx="-3" cy="19" r="4" fill="#7d4fc4"/></g>`,
    };
    // Hands: drawn over the body, in the same space as the face.
    const HANDS = {
        peace: (s, t) => line("M27 62Q36 48 33 30", 10, t) + line("M32 24 28 10M34 24 39 11", 4.4, s) + `<circle cx="33" cy="27" r="6.4" fill="${s}"/>`,
        wave: (s, t) => line("M-27 62Q-40 46-36 24", 10, t) + line("M-37 18-42 8M-36 17-36 5M-34 18-29 8", 3.6, s) + `<circle cx="-36" cy="20" r="6.6" fill="${s}"/>`,
        up: (s, t) => line("M-25 50Q-38 24-31-12M25 50Q38 24 31-12", 10, t) + `<circle cx="-30" cy="-17" r="7" fill="${s}"/><circle cx="30" cy="-17" r="7" fill="${s}"/>`,
        selfie: (s, t) => line("M-24 46Q-44 46-62 66", 13, t),
        phone: (s, t) => line("M26 64Q24 54 12 52", 9, t) + `<rect x="-6" y="40" width="15" height="24" rx="3" fill="#20242c"/><circle cx="10" cy="53" r="5.4" fill="${s}"/>`,
        chin: (s, t) => line("M-26 64Q-26 40-12 26", 10, t) + `<circle cx="-11" cy="21" r="6.6" fill="${s}"/>`,
        hug: (s, t) => line("M24 44Q44 44 52 56", 11, t) + `<circle cx="54" cy="57" r="6" fill="${s}"/>`,
    };

    /** One person, the middle of their face at (0, 0). `turn` is -1 to 1. */
    function person(id, o = {}) {
        const p = PEOPLE[id], { skin, trim } = p, top = o.top || p.top, hair = o.hair || p.hair, saree = id === "amma" || id === "ammamma";
        const [eyes, brows, mouth] = LOOKS[o.look || "smile"], turn = o.turn || 0, [sx, sy] = p.shape;
        const body =
            `<path d="M-34 66C-35 41-27 32-9 29H9C27 32 35 41 34 66V140H-34Z" fill="${top}"/>` +
            (saree ? `<path d="M-10 29C2 44 18 52 34 56V140H-2V66C-12 54-20 42-24 34Z" fill="${trim}" opacity=".9"/>` + line("M-13 30C0 46 16 55 33 60", 3, top)
                : id === "nanna" ? `<path d="M-9 29 0 41 9 29 13 33 3 48H-3L-13 33Z" fill="${trim}"/>`
                : line("M-10 29Q0 41 10 29", 3.4, trim));
        // What sits on the face moves with the turn of the head.
        const face =
            `<g transform="translate(${turn * 4.6} ${o.nod || 0})">` +
            `<circle cx="-11" cy="6" r="${mouth === "full" ? 5.5 : 4}" fill="#e5654e" opacity=".26"/><circle cx="11" cy="6" r="${mouth === "full" ? 5.5 : 4}" fill="#e5654e" opacity=".26"/>` +
            EYES[o.shades ? "shades" : eyes] + line(BROWS[brows], 1.7, id === "ammamma" || id === "tata" ? "#a9a4a0" : hair) +
            `<path d="M0 0Q${turn < 0 ? -2.8 : 2.8} 4 0 4.6" stroke="#7a3f22" stroke-width="1.3" stroke-linecap="round" fill="none" opacity=".55"/>` + MOUTHS[mouth] +
            (o.gap && mouth !== "blow" ? `<rect x="-1" y="7.6" width="2.6" height="2.8" fill="${LIP}"/>` : "") +
            (saree ? `<circle cx="0" cy="-10.5" r="1.7" fill="#c4202f"/>` : "") +
            (id === "ammamma" ? `<g fill="none" stroke="#5d4636" stroke-width="1.3"><circle cx="-7.5" cy="-2" r="5.8"/><circle cx="7.5" cy="-2" r="5.8"/><path d="M-1.7-2H1.7"/></g>` : "") +
            (id === "nanna" ? `<path d="M0 4.6C-4 2.6-9 4-11 7.6-7 8-3 7.8 0 6.6 3 7.8 7 8 11 7.6 9 4 4 2.6 0 4.6Z" fill="${hair}"/>` : "") +
            (id === "tata" ? `<path d="M0 4.6C-5 2-11 4-13 9-8 9-3 8 0 6.6 3 8 8 9 13 9 11 4 5 2 0 4.6Z" fill="${hair}"/>` : "") +
            (o.tear ? `<path d="M-12 2q-3 5 0 7 3-2 0-7M12 2q-3 5 0 7 3-2 0-7" fill="#8fd0f0"/>` : "") + `</g>`;
        return (
            `<g class="face" transform="translate(${o.x || 0} ${o.y || 0}) rotate(${o.tilt || 0}) scale(${(o.s || 1) * (p.size || 1)})">` +
            (HAIR.back[id] ? HAIR.back[id](hair) : "") + body +
            `<path d="M-6.5 14H6.5V29Q0 35-6.5 29Z" fill="${skin}"/><path d="M-6.5 18Q0 24 6.5 18V23Q0 28-6.5 23Z" fill="#7a3f22" opacity=".16"/>` +
            `<g transform="scale(${sx} ${sy})"><circle cx="${-17 + turn * 2}" cy="1" r="${3.6 - turn}" fill="${skin}"/><circle cx="${17 + turn * 2}" cy="1" r="${3.6 + turn}" fill="${skin}"/>` +
            (saree ? `<circle cx="-18" cy="9" r="1.8" fill="#f0b84a"/><circle cx="18" cy="9" r="1.8" fill="#f0b84a"/>` : "") +
            `<path d="M-17-4C-17-25 17-25 17-4 17 10 10 21 0 21S-17 10-17-4Z" fill="${skin}"/><path d="${HAIR.front[id]}" fill="${hair}"/>` + face + (WEARS[o.wear] || "") + `</g>` +
            (o.hands ? HANDS[o.hands](skin, saree ? skin : top) : "") + `</g>`
        );
    }

    const many = (n, f) => Array.from({ length: n }, (_, i) => f(i)).join("");
    const lamp = (x, y) => `<path d="M${x - 8} ${y}Q${x} ${y + 9} ${x + 8} ${y}Z" fill="#a8552f"/><path d="M${x} ${y - 11}Q${x + 5} ${y - 3} ${x} ${y}Q${x - 5} ${y - 3} ${x} ${y - 11}Z" fill="#ffd166"/><circle cx="${x}" cy="${y - 5}" r="13" fill="#ffb347" opacity=".25"/>`;
    const fill = (c) => `<rect width="240" height="160" fill="${c}"/>`;

    // Who is in each photo, where, and how they were feeling about it.
    const PHOTOS = [
        {
            name: "Meenu turns eight", when: "Mar 2023",
            back: fill("#f6d9c4") + `<path d="M0 18Q60 46 120 18T240 18" stroke="#c98d6c" fill="none"/>` + many(7, (i) => `<path d="M${14 + i * 33} ${i % 2 ? 24 : 31}h15l-7.5 15z" fill="${["#e5484d", "#3f8fb5", "#f2a33c", "#5a9d68"][i % 4]}"/>`),
            who: [["nanna", { x: 44, y: 70, look: "cheer", turn: 0.8 }], ["ammamma", { x: 200, y: 80, look: "soft", turn: -0.9, tilt: -5 }], ["amma", { x: 92, y: 74, look: "smile", turn: 0.9, tilt: 6 }], ["akka", { x: 146, y: 90, wear: "party", look: "blow", nod: 3 }]],
            over: `<rect x="106" y="128" width="78" height="32" rx="4" fill="#fff4e6"/><path d="M106 134q6.5 9 13 0t13 0 13 0 13 0 13 0 13 0v-6h-78z" fill="#e88aa0"/>` + [122, 134, 146, 158, 170].map((x) => `<path d="M${x} 128v-9" stroke="#6aa3c8" stroke-width="3"/><circle cx="${x + 2}" cy="116" r="2.6" fill="#ffc94d"/>`).join(""),
        },
        {
            name: "Out of shot, nearly", when: "Jan 2022",
            back: fill("#ffc78f") + `<rect y="58" width="240" height="46" fill="#5fa8b8"/><circle cx="196" cy="42" r="17" fill="#fff0c2"/><path d="M0 100Q60 90 120 100T240 98V160H0Z" fill="#efd3a1"/><path d="M150 66l16-22v22zM145 68h26l-5 7h-17z" fill="#fff"/>`,
            who: [["akka", { x: 196, y: 108, s: 1.16, look: "wink", tilt: 12, turn: -0.5, hands: "peace", top: "#3f8fb5", gap: 1 }], ["anna", { x: 92, y: 88, s: 1.72, look: "cool", shades: 1, tilt: -9, hands: "selfie" }]],
        },
        {
            name: "The wedding", when: "1998", old: true,
            back: fill("#b9564a") + `<path d="M0 0H240V16Q210 38 180 16T120 16 60 16 0 16Z" fill="#f0b84a"/>` + many(13, (i) => `<path d="M${i * 20} 14v${22 + (i % 2) * 12}" stroke="#fff1c9" stroke-width="4" stroke-dasharray="1 6" stroke-linecap="round"/>`),
            who: [["tata", { x: 34, y: 72, s: 0.94, look: "solemn", hair: "#5c524b" }], ["ammamma", { x: 207, y: 78, s: 0.9, look: "moved", turn: -0.7, hair: "#4a3b34" }], ["nanna", { x: 92, y: 68, wear: "garland", look: "solemn" }], ["amma", { x: 148, y: 74, wear: "garland", look: "shy", turn: -0.5, tilt: -5, nod: 2 }]],
        },
        {
            name: "Tata’s turn to keep watch", when: "Oct 2020",
            back: fill("#3f6d8c") + `<rect x="20" y="14" width="200" height="92" rx="10" fill="#bfe3f2"/><path d="M20 82Q70 56 118 80T220 72V96Q220 106 210 106H30Q20 106 20 96Z" fill="#7db27a"/><path d="M120 14v92" stroke="#3f6d8c" stroke-width="7"/><rect y="124" width="240" height="36" fill="#2f556f"/>`,
            who: [["tata", { x: 72, y: 82, s: 1.16, tilt: 17, look: "asleep", nod: 2 }], ["akka", { x: 168, y: 90, s: 1.22, turn: 1, look: "wow", tilt: 4, hands: "chin" }]],
            over: `<g fill="#fff" font-family="serif" font-style="italic"><text x="104" y="52" font-size="13">z</text><text x="113" y="42" font-size="17">z</text></g>`,
        },
        {
            name: "Holi, before the hose", when: "Mar 2024",
            back: fill("#fbe9c8") + `<circle cx="50" cy="44" r="38" fill="#f38bb8" opacity=".6"/><circle cx="188" cy="40" r="44" fill="#69c9c0" opacity=".6"/><circle cx="120" cy="26" r="32" fill="#f7d046" opacity=".7"/><circle cx="214" cy="112" r="30" fill="#a583dd" opacity=".5"/><circle cx="18" cy="120" r="30" fill="#f7a046" opacity=".5"/>`,
            who: [["amma", { x: 192, y: 76, s: 1.02, wear: "colour", look: "wow", turn: -0.7, tilt: 8, top: "#f4f4f0", trim: "#fff" }], ["anna", { x: 58, y: 70, s: 1.08, wear: "colour2", look: "tongue", tilt: -9, top: "#f4f4f0" }], ["akka", { x: 126, y: 94, s: 1.1, wear: "colour", look: "cheer", hands: "up", top: "#f4f4f0" }]],
        },
        {
            name: "Minus four at Rohtang", when: "Dec 2019",
            back: fill("#a9d0ea") + `<path d="M0 92 48 34 84 74 132 18 188 80 214 56 240 84V160H0Z" fill="#7d9bb8"/><path d="M48 34 64 52 52 56 40 48ZM132 18 154 43 138 42 128 52 114 40ZM214 56 226 68 208 68Z" fill="#fff"/><path d="M0 118Q80 98 240 116V160H0Z" fill="#f4f9fd"/>` + many(22, (i) => `<circle cx="${(i * 53) % 240}" cy="${(i * 37) % 150}" r="1.8" fill="#fff"/>`),
            who: [["nanna", { x: 86, y: 80, s: 1.16, wear: "wool2", look: "brr" }], ["amma", { x: 154, y: 80, s: 1.12, wear: "wool", tilt: -10, turn: -0.9, look: "laugh", top: "#8c4fa3" }]],
        },
        {
            name: "Caught", when: "May 2021",
            back: fill("#f3e3c3") + `<rect x="0" y="18" width="240" height="7" fill="#b98a5a"/>` + [["#c75b4a", 18], ["#5a8f7b", 44], ["#e0a63c", 70], ["#7c6aa8", 178], ["#c75b4a", 206]].map(([c, x]) => `<rect x="${x}" y="1" width="17" height="17" rx="3" fill="${c}"/>`).join("") + `<rect x="104" y="36" width="56" height="44" fill="#cfe8f2" stroke="#fff" stroke-width="5"/>`,
            who: [["amma", { x: 70, y: 76, s: 1.08, look: "reading", turn: 0.5, nod: 3, top: "#3b8c88" }], ["anna", { x: 182, y: 76, s: 1.08, look: "sneaky", turn: -0.4, tilt: 4, top: "#c9803a" }]],
            over: `<rect y="134" width="240" height="26" fill="#8a5a3c"/><path d="M84 122h62q-2 18-20 18h-22q-18 0-20-18z" fill="#33363f"/><path d="M146 126h30" stroke="#33363f" stroke-width="6" stroke-linecap="round"/><path d="M104 114q-6-8 0-15t0-14M124 114q-6-8 0-15t0-14" stroke="#fff" stroke-width="3" fill="none" opacity=".7" stroke-linecap="round"/><circle cx="206" cy="136" r="7" fill="#e0a63c"/><circle cx="216" cy="140" r="7" fill="#d4932c"/>`,
        },
        {
            name: "Diwali at Ammamma’s", when: "Nov 2023",
            back: fill("#3a2350") + `<rect y="118" width="240" height="42" fill="#55336b"/>` + many(17, (i) => `<circle cx="${(i + 0.5) * 14}" cy="${14 + Math.sin((i + 0.5) / 17 * 9.4) ** 2 * 9}" r="2.6" fill="${["#ffd166", "#ff8a5b", "#fff1c9"][i % 3]}"/>`),
            who: [["nanna", { x: 32, y: 66, s: 0.84, top: "#e8dcc2", look: "soft", turn: 0.9 }], ["anna", { x: 209, y: 64, s: 0.86, top: "#b4552d", look: "smirk", turn: -0.6, nod: 4, hands: "phone" }], ["amma", { x: 78, y: 72, s: 0.88, top: "#7c3aa0", look: "laugh", tilt: 5 }], ["akka", { x: 121, y: 92, s: 0.98, top: "#d6336c", look: "wow", nod: 3 }], ["ammamma", { x: 164, y: 70, s: 0.9, look: "moved", turn: -0.6, tilt: -6 }]],
            over: [26, 73, 120, 167, 214].map((x) => lamp(x, 148)).join(""),
        },
        {
            name: "He cried. Nanna nearly did.", when: "2004", old: true,
            back: fill("#cfd8d2") + `<path d="M0 0h52q-8 80-30 160H0ZM240 0h-52q8 80 30 160h22Z" fill="#8f5f52"/>`,
            who: [["nanna", { x: 78, y: 66, s: 1.02, look: "brr", turn: 0.6 }], ["amma", { x: 162, y: 68, s: 1.02, look: "soft", turn: -0.9, tilt: -7 }], ["anna", { x: 121, y: 102, s: 0.78, look: "cry", tear: 1, tilt: 5 }]],
        },
        {
            name: "Kittu, graduate", when: "Jun 2022",
            back: fill("#bfe0ee") + `<rect x="34" y="34" width="172" height="90" fill="#e9dcc3"/><path d="M26 36 120 6 214 36Z" fill="#d6c4a2"/>` + [50, 82, 114, 146, 178].map((x) => `<rect x="${x}" y="40" width="12" height="80" fill="#fff7e6"/>`).join("") + `<rect y="120" width="240" height="40" fill="#8dba78"/>`,
            who: [["nanna", { x: 48, y: 82, look: "moved", tear: 1, turn: 0.6 }], ["amma", { x: 194, y: 84, tilt: -8, turn: -0.7, look: "smile" }], ["anna", { x: 120, y: 72, s: 1.12, wear: "grad", look: "cheer", top: "#23262d", tilt: 3 }]],
        },
        {
            name: "The good part", when: "Aug 2021",
            back: fill("#dfe6d3") + `<rect x="26" y="12" width="46" height="38" rx="2" fill="#fff"/><rect x="31" y="17" width="36" height="28" fill="#9fc3d8"/><path d="M206 20v70M194 20h24l8 24h-40z" fill="#f3c969" stroke="#b58a3c" stroke-width="2"/><rect x="12" y="84" width="216" height="76" rx="18" fill="#b9684a"/><rect x="24" y="72" width="192" height="60" rx="16" fill="#cd7c5b"/>`,
            who: [["ammamma", { x: 92, y: 74, s: 1.14, tilt: 6, look: "reading", nod: 4, turn: 0.3 }], ["akka", { x: 156, y: 90, s: 1.14, tilt: -10, top: "#7c9fd6", look: "wow", turn: -0.6 }]],
            over: `<path d="M86 138q18-9 36 0 18-9 36 0v22H86z" fill="#fff"/><path d="M122 138v22" stroke="#c9c2b4" stroke-width="2"/>`,
        },
        {
            name: "Last over", when: "Nov 2023",
            back: fill("#2f3b52") + `<rect x="60" y="8" width="120" height="50" rx="4" fill="#0f1420"/><rect x="65" y="13" width="110" height="40" fill="#5da35a"/><ellipse cx="120" cy="36" rx="46" ry="12" fill="#6fb56b"/><rect x="117" y="27" width="6" height="18" fill="#dcc794"/><rect y="132" width="240" height="28" fill="#6a4a3f"/>`,
            who: [["tata", { x: 120, y: 92, s: 0.98, look: "wow" }], ["anna", { x: 48, y: 92, s: 1.04, look: "cheer", hands: "up", tilt: -5, top: "#2f7fc4" }], ["nanna", { x: 193, y: 90, s: 1.02, look: "cheer", hands: "up", tilt: 6, top: "#2f7fc4" }]],
        },
        {
            name: "Six in the morning, Agra", when: "Feb 2022",
            back: fill("#f7d3c0") + `<circle cx="186" cy="60" r="15" fill="#fff3da"/><g fill="#fffaf2"><rect x="82" y="50" width="76" height="46"/><path d="M96 50Q94 18 120 8 146 18 144 50Z"/><rect x="58" y="26" width="7" height="70"/><rect x="175" y="26" width="7" height="70"/><path d="M110 96V72q10-14 20 0v24z" fill="#e5cdbd"/></g><rect y="96" width="240" height="64" fill="#9bb894"/><path d="M104 96h32l22 64H82z" fill="#bcd9e6"/>`,
            who: [["nanna", { x: 52, y: 92, s: 0.98, look: "yawn", tilt: -6 }], ["akka", { x: 196, y: 106, s: 1.02, look: "asleep", tilt: -18 }], ["amma", { x: 152, y: 88, s: 0.98, look: "smile", tilt: 5 }]],
        },
        {
            name: "Tata’s eightieth", when: "Sep 2018",
            back: fill("#dfe9d8") + [["#e5484d", 22, 30], ["#f2a33c", 46, 18], ["#3f8fb5", 196, 20], ["#b565a7", 220, 34]].map(([c, x, y]) => `<path d="M${x} ${y + 14}q4 24-2 50" stroke="#a9b3a2" fill="none"/><ellipse cx="${x}" cy="${y}" rx="12" ry="15" fill="${c}"/>`).join(""),
            who: [["anna", { x: 32, y: 86, s: 0.92, look: "smirk", turn: 0.7 }], ["akka", { x: 212, y: 100, s: 0.94, look: "tongue", gap: 1, tilt: 8 }], ["tata", { x: 96, y: 74, s: 1.08, wear: "party", look: "fed", turn: 0.6 }], ["ammamma", { x: 160, y: 78, s: 1.02, look: "laugh", turn: -0.8, tilt: -4 }]],
            over: `<path d="M140 128 116 92" stroke="#d0996f" stroke-width="9" stroke-linecap="round"/><rect x="106" y="80" width="13" height="10" rx="2" fill="#fff4e6"/><path d="M106 80h13v4h-13z" fill="#e88aa0"/>`,
        },
        {
            name: "Rain, finally", when: "Jul 2023",
            back: fill("#7f9db0") + `<path d="M0 60h40v66H0zM46 40h44v86H46zM176 50h64v76h-64z" fill="#6d8a9c"/><rect y="126" width="240" height="34" fill="#5d7a8c"/>` + many(34, (i) => `<path d="M${(i * 47) % 240} ${(i * 31) % 120}l-4 12" stroke="#dcecf4" stroke-width="1.6" opacity=".75"/>`),
            who: [["amma", { x: 84, y: 86, look: "laugh", turn: 0.8, tilt: 5 }], ["akka", { x: 182, y: 96, s: 1.12, look: "tongue", tilt: 14, nod: -4, hands: "up", top: "#f2d03c" }]],
            over: `<path d="M98 44V136" stroke="#4a3328" stroke-width="3"/><path d="M20 50Q28 6 98 6T176 50Q156 40 137 50 118 40 98 50 78 40 59 50 40 40 20 50Z" fill="#e5484d"/><path d="M59 50Q64 16 98 6 132 16 137 50 118 40 98 50 78 40 59 50Z" fill="#f2777a"/>`,
        },
    ];

    const total = {}, names = {};
    PHOTOS.forEach((p) => p.who.forEach(([id]) => (total[id] = (total[id] || 0) + 1)));
    const ids = Object.keys(PEOPLE), faces = Object.values(total).reduce((a, b) => a + b, 0);

    for (const p of PHOTOS) {
        const fig = document.createElement("figure");
        fig.innerHTML =
            `<div class="people-photo${p.old ? " old" : ""}"><svg viewBox="0 0 240 160" role="img" aria-label="${p.name}">${p.back}${p.who.map(([id, o]) => person(id, o)).join("")}${p.over || ""}</svg></div>` +
            `<figcaption>${p.name}<time>${p.when}</time></figcaption>`;
        for (const [id, o] of p.who) {
            // In a crowd, every other name goes above, left to right.
            const high = p.who.length > 3 && p.who.filter(([, b]) => b.x < o.x).length % 2;
            const size = 46 * (o.s || 1) * (PEOPLE[id].size || 1), box = document.createElement("span");
            box.className = "people-box" + (high ? " high" : "");
            box.dataset.id = id;
            box.style.cssText = `left:${((o.x - size / 2) / 240) * 100}%;top:${((o.y - size / 2 - 1) / 160) * 100}%;width:${(size / 240) * 100}%;height:${(size / 160) * 100}%`;
            box.append(document.createElement("b"));
            fig.firstChild.append(box);
        }
        wall.append(fig);
    }
    const boxes = [...wall.querySelectorAll(".people-box")];

    /** Only the photos this person is in; all of them for none. */
    function only(id) {
        for (const fig of wall.children) fig.classList.toggle("without", !!id && !fig.querySelector(`.people-box[data-id="${id}"]`));
        for (const b of boxes) b.classList.toggle("theirs", b.dataset.id === id);
    }
    function name(id, text) {
        names[id] = text.trim();
        for (const b of boxes) if (b.dataset.id === id) b.firstChild.textContent = names[id];
        const left = ids.filter((i) => !names[i]).length;
        status.textContent = left === 0 ? `Everyone named, in all ${PHOTOS.length} photos` : left <= 2 ? (left === 2 ? "Two still to name. Their photos are a clue." : "One to go") : `${faces} faces, ${ids.length} people`;
    }

    const wait = (ms) => new Promise((done) => setTimeout(done, still ? 0 : ms));
    find.addEventListener("click", async () => {
        find.disabled = true;
        status.textContent = "Looking for faces…";
        for (const b of boxes) {
            b.classList.add("on");
            await wait(38);
        }
        await wait(250);
        status.textContent = `${faces} faces, ${ids.length} people`;
        const inputs = {};
        for (const id of ids) {
            const card = document.createElement("label");
            card.className = "people-who";
            card.innerHTML = `<svg viewBox="-27 -30 54 54" aria-hidden="true"><rect x="-27" y="-30" width="54" height="54" fill="#e9dfd2"/>${person(id, { look: id === "tata" || id === "ammamma" ? "soft" : "smile" })}</svg><span><input type="text" maxlength="14" autocomplete="off" placeholder="Who’s this?" aria-label="Name this person" /><small>${total[id]} photos</small></span>`;
            const input = (inputs[id] = card.querySelector("input"));
            input.addEventListener("input", () => name(id, input.value));
            input.addEventListener("focus", () => only(id));
            input.addEventListener("blur", () => only(null));
            input.addEventListener("keydown", (e) => e.key === "Enter" && input.blur());
            card.addEventListener("pointerenter", () => only(id));
            card.addEventListener("pointerleave", () => only(row.contains(document.activeElement) ? document.activeElement.closest("label").dataset.id : null));
            card.dataset.id = id;
            row.append(card);
            await wait(70);
        }
        find.hidden = true;
        root.classList.add("found");
        for (const id of ids.filter((i) => PEOPLE[i].known)) {
            await wait(260);
            if (inputs[id].value || inputs[id].matches(":focus")) continue;
            inputs[id].value = PEOPLE[id].known;
            name(id, inputs[id].value);
        }
        root.classList.add("asking");
    });
})();
