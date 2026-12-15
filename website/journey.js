// The Journeys demo: a small real flight over real terrain, drawn with
// plain WebGL. Loaded by index.html when the section comes near the screen.
(function () {
    const root = document.getElementById("journey");
    const $ = (name) => root.querySelector(".journey-" + name);
    const land = $("land"), lines = $("lines"), scrub = $("scrub"), btn = $("play");
    const gl = land.getContext("webgl2", { antialias: true });
    if (!gl) return; // the picture behind stays

    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const N = 384; // heights along each side of a square of land
    const ROUTE = {"car":[0.135,0.3351,0.1401,0.335,0.1456,0.3339,0.1499,0.3309,0.1517,0.3268,0.1515,0.3215,0.153,0.317,0.1568,0.3137,0.1626,0.3115,0.1669,0.3082,0.1703,0.304,0.1738,0.2998,0.1787,0.2967,0.1829,0.2959,0.1868,0.2972,0.1905,0.3003,0.1947,0.3041,0.198,0.3051,0.2011,0.3038,0.2051,0.2999,0.2104,0.2965,0.216,0.2938,0.2219,0.2917,0.228,0.2899,0.2341,0.2884,0.2401,0.2868,0.2462,0.285,0.2521,0.2829,0.2578,0.2803,0.2634,0.2774,0.2687,0.274,0.2738,0.2703,0.2786,0.2663,0.2832,0.262,0.2877,0.2577,0.2924,0.2534,0.2973,0.2495,0.3025,0.2462,0.3082,0.2434,0.314,0.2411,0.3198,0.2387,0.3257,0.2364,0.3315,0.234,0.3374,0.2318,0.3433,0.2296,0.3492,0.2275,0.3552,0.2256,0.3613,0.224,0.3673,0.2222,0.3732,0.22,0.3787,0.2172,0.3841,0.214,0.3898,0.2114,0.3956,0.2092,0.4015,0.207,0.4074,0.2054,0.4134,0.2051,0.4196,0.2059,0.4258,0.206,0.4316,0.2045,0.437,0.2016,0.4423,0.1985,0.448,0.1962,0.4539,0.1943,0.4599,0.1924,0.4658,0.1905,0.4713,0.1879,0.4769,0.1857,0.4826,0.1836,0.4884,0.1818,0.4936,0.1787,0.4982,0.1746,0.5026,0.1701,0.5073,0.1661,0.5124,0.1625,0.518,0.16,0.524,0.1588,0.5302,0.1581,0.5363,0.1572,0.5423,0.1559,0.5483,0.1557,0.5541,0.1567,0.5596,0.1586,0.565,0.1605,0.5706,0.1624,0.5765,0.1644,0.5826,0.1661,0.5887,0.1672,0.595,0.1674,0.6012,0.1668,0.6073,0.1655,0.6134,0.164,0.6195,0.1623,0.6256,0.1609,0.6318,0.16,0.6381,0.1597,0.6443,0.16,0.6505,0.1609,0.6567,0.162,0.6629,0.1632,0.669,0.1647,0.6748,0.1664,0.6804,0.1671,0.6862,0.167,0.6922,0.1659,0.6982,0.1652,0.7041,0.1643,0.7101,0.1637,0.7162,0.1636,0.7224,0.1646,0.7286,0.1657,0.7348,0.1667,0.7411,0.1672,0.7474,0.1674,0.7536,0.1672,0.7599,0.1669,0.7662,0.1665,0.7725,0.166,0.7788,0.1655,0.785,0.1648,0.7912,0.164,0.7975,0.1634,0.8037,0.1634,0.8099,0.164,0.8161,0.1651,0.8223,0.1663,0.8284,0.1679,0.8342,0.1701,0.8397,0.1723,0.8451,0.1736,0.8496,0.1755,0.8526,0.1789,0.8549,0.1833,0.8584,0.187,0.8636,0.1896,0.868,0.1927,0.8709,0.1972,0.8721,0.2028,0.8731,0.209,0.8742,0.2151,0.8747,0.2212,0.8745,0.2274,0.8736,0.2335,0.8723,0.2397,0.8714,0.2458,0.871,0.2519,0.8711,0.2581,0.8702,0.264,0.8693,0.2699,0.868,0.2757,0.8672,0.2816,0.8663,0.2877,0.8659,0.2937,0.8652,0.2996,0.8638,0.3054,0.8608,0.3103,0.8585,0.3148,0.8584,0.3175,0.8578,0.3196,0.856,0.3203,0.8513,0.3223,0.8466,0.3248,0.8425,0.3292,0.8393,0.3342,0.8368,0.3399,0.8333,0.3446,0.8284,0.3479,0.8225,0.3501,0.8168,0.3522,0.8114,0.355,0.8067,0.3587,0.8027,0.3632,0.7986,0.3676,0.7945,0.372,0.7903,0.3765,0.7867,0.3815,0.7838,0.387,0.7813,0.3927,0.7785,0.3981,0.7754,0.4032,0.773,0.4084,0.7711,0.4141,0.7689,0.4194,0.7661,0.4245,0.7645,0.4298,0.7639,0.4357,0.7625,0.4415,0.76,0.447,0.7576,0.4526,0.7555,0.458,0.7533,0.4634,0.752,0.4689,0.7522,0.4748,0.7528,0.4808,0.7531,0.4868,0.7524,0.4928,0.7523,0.4988,0.7524,0.5049,0.7519,0.5108,0.7503,0.5167,0.7486,0.5225,0.747,0.5285,0.7472,0.5341,0.747,0.5398,0.747,0.5447,0.745,0.5498,0.7422,0.5545,0.7396,0.56,0.7378,0.5658,0.7365,0.5719,0.7359,0.578,0.7356,0.5842,0.7363,0.5904,0.7363,0.5966,0.7362,0.6027,0.7352,0.6089,0.7342,0.6151,0.7329,0.6212,0.7316,0.6273,0.7304,0.6332],"foot":[0.7304,0.6332,0.7302,0.6357,0.7294,0.6385,0.7283,0.6418,0.7278,0.6452,0.7282,0.6484,0.7284,0.6516,0.7281,0.6547,0.7269,0.658,0.7259,0.6613,0.7249,0.6647,0.7241,0.668,0.723,0.6712,0.7218,0.6743,0.72,0.6774,0.7181,0.6804,0.7161,0.6834,0.7143,0.6863,0.7124,0.689,0.7102,0.6917,0.7085,0.6945,0.7069,0.6975,0.7054,0.7005,0.7034,0.7034,0.7016,0.7064,0.6995,0.7093,0.6972,0.712,0.6949,0.7143,0.6933,0.7169,0.6933,0.7194,0.694,0.7222,0.6944,0.7251,0.6939,0.7283,0.6926,0.7315,0.6912,0.7345,0.6905,0.7373,0.6909,0.74,0.6913,0.7427,0.6908,0.7455,0.6886,0.7482,0.6865,0.7508,0.6841,0.7532,0.6818,0.7555,0.6799,0.7579,0.6784,0.7604,0.6787,0.7626,0.6803,0.7636,0.6832,0.7639,0.685,0.763,0.6866,0.7616,0.6876,0.7609,0.6899,0.7619,0.6923,0.7635,0.6943,0.7633,0.6964,0.7624,0.6978,0.7609,0.6998,0.761,0.7019,0.7612,0.7046,0.762,0.7077,0.7629,0.7096,0.7647,0.7097,0.7675,0.7079,0.7701,0.7059,0.7723,0.7045,0.7745,0.7052,0.7766,0.7075,0.7782,0.7103,0.7796,0.7129,0.7815,0.7156,0.7831,0.7186,0.7846,0.7214,0.7863,0.7232,0.7888,0.7228,0.791,0.7208,0.7922,0.7178,0.7925,0.7151,0.792,0.7136,0.7926,0.7128,0.7925,0.7132,0.7928,0.7144,0.7921,0.7164,0.7921,0.7192,0.7922,0.7223,0.7918,0.7257,0.7914,0.729,0.7916,0.7321,0.7931,0.7351,0.7947,0.7382,0.7956,0.7416,0.7954],"high":[481,482,482,480,482,485,486,495,508,516,531,545,543,529,505,490,491,492,495,497,495,491,493,496,494,495,494,497,493,495,496,498,501,500,502,501,512,509,512,510,510,513,514,527,523,514,511,513,511,518,517,525,524,521,531,541,523,586,525,521,560,560,578,572,576,587,576,582,560,556,561,569,590,598,602,602,621,627,625,621,626,627,624,618,617,619,620,619,619,620,623,621,622,622,625,623,625,625,624,625,626,631,627,634,630,636,630,632,633,631,634,629,633,632,633,635,636,636,635,638,637,638,636,639,639,641,641,640,642,643,644,643,645,654,661,669,664,655,656,658,659,672,670,699,670,684,684,687,705,692,690,690,704,706,734,790,779,778,820,855,887,881,951,1127,1461,1525,1417,1208,1077,950,961,996,1009,1032,1068,1063,1085,1076,1066,1085,1094,1102,1101,1125,1123,1128,1139,1174,1202,1213,1245,1243,1227,1227,1237,1241,1256,1237,1252,1258,1280,1280,1322,1330,1367,1404,1434,1427,1406,1402,1405,1419,1420,1418,1423,1425,1426,1428,1430,1443,1443,1440,1451,1456,1459,1443,1452,1473,1466,1480,1492,1511,1523,1532,1527,1529,1520,1532,1550,1591,1578,1603,1604,1595,1609,1598,1603,1605,1611,1609,1610,1609,1617,1633,1664,1670,1675,1683,1727,1748,1779,1767,1815,1843,1832,1846,1869,1913,1961,2029,2049,2099,2112,2155,2214,2229,2263,2310,2336,2349,2378,2413,2464,2515,2557,2594,2625,2664,2717,2751,2782,2836,2877,2886,2869,2821,2786,2777,2776,2777,2779,2796,2837,2879,2900,2933,2983,2995,3048,3086]};

    // Points on the near path: 0-60 fly in, 60-280 drive, 280-369 climb.
    const SION = 69, VISP = 195, ZERMATT = 310, LAKE = 359, TOP = 369;
    // Two squares of land, each 1 unit wide here: the Alps, and the way there.
    // "air" is where a path touches the ground; heights are drawn taller than
    // they are, as in the app, and much taller on the wide one.
    const near = {
        files: ["height.png", "land.webp"],
        rise: 1.45 / 57084,
        air: 60,
        peaks: [
            ["Matterhorn", 0.5717, 0.8138],
            ["Weisshorn", 0.6486, 0.5806],
            ["Dom", 0.8425, 0.5985],
            ["Monte Rosa", 0.8547, 0.9098],
        ],
        names: [["Sion", SION], ["Visp", VISP], ["Zermatt", ZERMATT], ["Gornergrat", TOP]],
    };
    const wide = {
        files: ["height-wide.png", "land-wide.webp"],
        rise: 10 / 1280000,
        air: 80,
        peaks: [],
        names: [["London", 0], ["Sion", 80]],
    };
    // Time, land, place on the path, look direction, pitch, distance, whole
    // map or not. Two at one time are a change of land, hidden by cloud.
    const SHOTS = [
        [0, near, 0, 152, 36, 1.3, 1],
        [1.8, near, 0, 146, 35, 1.22, 1],
        [1.8, wide, 0, 118, 40, 0.5, 0],
        [4.2, wide, 3, 124, 36, 0.4, 0],
        [9.6, wide, 64, 138, 31, 0.36, 0],
        [11, wide, 79, 138, 33, 0.22, 0],
        [11, near, 10, 130, 29, 0.5, 0.1],
        [15.8, near, 60, 80, 24, 0.38, 0],
        [17, near, SION, 70, 22, 0.29, 0],
        [21.4, near, SION, 84, 21, 0.27, 0],
        [28.5, near, 150, 96, 28, 0.36, 0],
        [32, near, VISP, 166, 27, 0.36, 0],
        [38, near, 268, 196, 24, 0.32, 0],
        [42.5, near, ZERMATT, 204, 22, 0.32, 0],
        [48.7, near, ZERMATT, 222, 20, 0.3, 0],
        [53.7, near, LAKE, 250, 17, 0.25, 0],
        [58.1, near, LAKE, 265, 15, 0.23, 0],
        [60.5, near, TOP, 160, 21, 0.25, 0],
        [65, near, TOP, 130, 19, 0.24, 0],
        // and home
        [67.5, near, 364, 60, 23, 0.28, 0],
        [71.5, near, ZERMATT, 2, 27, 0.42, 0],
        [74.8, near, VISP, -62, 27, 0.48, 0],
        [78.6, near, 64, -80, 25, 0.38, 0],
        [82.5, near, 22, -56, 27, 0.4, 0],
        [82.5, wide, 78, -56, 27, 0.2, 0],
        [86, wide, 66, -50, 31, 0.3, 0],
        [91.5, wide, 8, -42, 36, 0.34, 0],
        [93.5, wide, 0, -40, 40, 0.42, 0],
        [97.5, wide, 0, -26, 50, 1.08, 1],
    ];
    const END = SHOTS[SHOTS.length - 1][0];
    const CUTS = SHOTS.filter((s, i) => i && s[0] === SHOTS[i - 1][0]).map((s) => s[0]);
    // The photos the way is made from: where on it, the time they were taken,
    // and which way along it when it is passed twice. The ones with a stay
    // are stopped at; the others are shown in passing.
    const STOPS = [
        { on: wide, at: 1, photo: "gate", name: "Gate C54", clock: "07:10" },
        { on: wide, at: 12, photo: "channel", name: "Over the Channel", clock: "08:05" },
        { on: wide, at: 52, photo: "clouds", name: "Window seat", clock: "08:40" },
        { on: near, at: 24, photo: "plane", name: "The Alps", clock: "09:15" },
        { on: near, at: 50, photo: "landing", name: "Coming in to land", clock: "09:31" },
        { on: near, at: SION, photo: "sion", name: "Sion", clock: "12:20", stay: [17, 21.4] },
        { on: near, at: 80, photo: "vines", name: "Vineyards at Clavau", clock: "09:45" },
        { on: near, at: 139, photo: "leuk", name: "Leuk", clock: "10:30" },
        { on: near, at: VISP, photo: "visp", name: "Visp", clock: "11:15" },
        { on: near, at: 243, photo: "sheep", name: "The locals", clock: "12:05" },
        { on: near, at: 279, photo: "tasch", name: "Täsch, where cars stop", clock: "12:50" },
        { on: near, at: ZERMATT, photo: "zermatt", name: "Zermatt", clock: "15:30", stay: [42.4, 46] },
        { on: near, at: ZERMATT, photo: "fondue", name: "Dinner", clock: "20:15", stay: [46, 48.8] },
        { on: near, at: 344, photo: "riffelberg", name: "From the train up", clock: "09:20" },
        { on: near, at: LAKE, photo: "riffelsee", name: "Riffelsee", clock: "10:40", stay: [53.6, 58.2] },
        { on: near, at: TOP, photo: "gornergrat", name: "Gornergrat", clock: "12:30", stay: [60.4, 65] },
        { on: near, at: 364, photo: "train", name: "The train down", clock: "14:10", back: true },
        { on: wide, at: 70, photo: "evening", name: "Heading home", clock: "20:50", stay: [80.6, 86.2], small: true },
    ];
    const DAYS = [
        [0, STOPS.length + " photos", "London → Gornergrat"],
        [1.8, "Friday", "Flying to Sion"],
        [15.8, "Friday", "Sion"],
        [21.4, "Saturday", "Sion → Zermatt"],
        [48.8, "Sunday", "Zermatt → Gornergrat"],
        [65, "Sunday", "Back down to Sion"],
        [78.6, "Sunday", "Flying home"],
        [94.5, STOPS.length + " photos", "There and back"],
    ];

    let here = near, heights, path, cam, sway = 0;
    let time = 0, playing = false, seen = true, queued = false, last = 0, idle = !still;
    let W = 0, H = 0;

    const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
    const ease = (v) => v * v * (3 - 2 * v);
    const mix = (a, b, k) => a + (b - a) * k;

    /** Height of the land in metres. */
    function metres(x, z) {
        const a = clamp(x, 0, 1) * (N - 1.001), b = clamp(z, 0, 1) * (N - 1.001);
        const i = a | 0, j = b | 0, u = a - i, v = b - j, k = j * N + i;
        return mix(mix(heights[k], heights[k + 1], u), mix(heights[k + N], heights[k + N + 1], u), v);
    }
    /** Height of a place on the path, as read. */
    const high = (p) => Math.round(ROUTE.high[clamp(Math.round(p) - 60, 0, ROUTE.high.length - 1)]).toLocaleString("en") + "\u00a0m";

    function enter(land) {
        here = land;
        heights = land.heights;
        path = land.path;
    }

    /** A flight that ends on the ground at (x, z). */
    function flight(n, x0, z0, from, x, z, rise) {
        return Array.from({ length: n }, (_, i) => {
            const k = i / n;
            return [mix(x0, x, k), mix(from, metres(x, z) * here.rise, ease(k)) + rise * Math.sin(Math.PI * k), mix(z0, z, k)];
        });
    }
    near.way = () => {
        const out = flight(60, -0.31, -0.15, 0.13, ROUTE.car[0], ROUTE.car[1], 0.07);
        for (const leg of [ROUTE.car, ROUTE.foot])
            for (let i = 0; i < leg.length; i += 2)
                out.push([leg[i], metres(leg[i], leg[i + 1]) * near.rise + 0.0012, leg[i + 1]]);
        return out;
    };
    wide.way = () => flight(81, 0.2545, 0.2951, 0.002, 0.678, 0.7517, 0.075);

    function along(p) {
        const i = clamp(Math.floor(p), 0, path.length - 2), k = clamp(p - i, 0, 1);
        return [0, 1, 2].map((a) => mix(path[i][a], path[i + 1][a], k));
    }

    // Between two shots every value runs on smoothly, at rest only where it
    // holds or turns, so the flight never stops on its way.
    const slopes = SHOTS.map((s, i) => {
        const a = SHOTS[i - 1], b = SHOTS[i + 1];
        const rate = (p, q, j) => (value(q, j) - value(p, j)) / (q[0] - p[0]);
        return s.map((_, j) => {
            if (j < 2 || !a || !b) return 0;
            if (a[0] === s[0]) return rate(s, b, j);
            if (b[0] === s[0]) return rate(a, s, j);
            const u = rate(a, s, j), v = rate(s, b, j);
            return u * v <= 0 ? 0 : (2 * u * v) / (u + v);
        });
    });
    // A distance seems to change evenly when it is multiplied, not added to.
    function value(s, j) {
        return j === 5 ? Math.log(s[5]) : s[j];
    }
    function shot(t) {
        let i = 0;
        while (i < SHOTS.length - 2 && t >= SHOTS[i + 1][0]) i++;
        const a = SHOTS[i], b = SHOTS[i + 1], w = b[0] - a[0], k = clamp((t - a[0]) / w, 0, 1), l = 1 - k;
        const at = (j) =>
            l * l * (1 + 2 * k) * value(a, j) + k * k * (3 - 2 * k) * value(b, j) +
            w * k * l * (l * slopes[i][j] - k * slopes[i + 1][j]);
        return { land: a[1], p: at(2), look: at(3), pitch: at(4), far: Math.exp(at(5)), over: at(6) };
    }
    // Once a path has been travelled to its end, all of it stays drawn.
    for (const land of [near, wide]) {
        const all = SHOTS.filter((s) => s[1] === land), most = Math.max(...all.map((s) => s[2]));
        land.since = all.find((s) => s[2] === most)[0];
    }

    // When each photo comes by: while the place is passed, or stayed at.
    for (const s of STOPS) {
        if (s.stay) [s.from, s.to] = s.stay;
        else {
            let t = s.back ? Math.max(near.since, wide.since) + 4 : 0, was = null;
            for (; t < END; t += 0.02) {
                const { land: l, p } = shot(t), side = l === s.on ? Math.sign(p - s.at) : null;
                if (side !== null && was !== null && side !== was) break;
                was = side;
            }
            s.from = t - 1;
            s.to = t + 1.3;
        }
        s.rest = (s.from + s.to) / 2;
    }
    STOPS.forEach((s, i) => (s.to = Math.min(s.to, (STOPS[i + 1] || { from: END }).from)));

    /** How fast the film runs: nearly still for a moment at each photo. */
    function pace(t) {
        let v = 1;
        for (const s of STOPS) if (!s.stay) v -= 0.86 * Math.exp(-(((t - s.rest) / 0.3) ** 2));
        return Math.max(0.12, v);
    }

    function aim(t) {
        const s = shot(t);
        enter(s.land);
        // Follow a smoothed way, so bends in the road don't shake the view.
        const to = [0, 0, 0];
        for (let d = -8; d <= 8; d += 2)
            along(clamp(s.p + d, 0, path.length - 1)).forEach((v, a) => (to[a] += v / 9));
        [0.5, 0.04, 0.5].forEach((v, a) => (to[a] = mix(to[a], v, s.over)));
        sway = idle ? Math.sin(performance.now() / 5200) * 9 : sway * 0.96;
        const a = ((s.look + sway) * Math.PI) / 180, e = (s.pitch * Math.PI) / 180;
        const far = s.far * (W < H ? 1.35 : 1);
        const eye = [
            to[0] - Math.sin(a) * Math.cos(e) * far,
            to[1] + Math.sin(e) * far,
            to[2] + Math.cos(a) * Math.cos(e) * far,
        ];
        eye[1] = Math.max(eye[1], metres(eye[0], eye[2]) * here.rise + 0.014);
        const n = Math.hypot(...to.map((v, i) => v - eye[i]));
        const f = to.map((v, i) => (v - eye[i]) / n);
        const m = Math.hypot(f[0], f[2]);
        const r = [-f[2] / m, 0, f[0] / m];
        const u = [r[1] * f[2] - r[2] * f[1], r[2] * f[0] - r[0] * f[2], r[0] * f[1] - r[1] * f[0]];
        cam = { eye, f, r, u, tan: Math.tan((38 * Math.PI) / 360), p: s.p, over: s.over, gone: t >= here.since ? path.length - 1 : s.p };
    }

    function project(p) {
        const d = p.map((v, i) => v - cam.eye[i]);
        const dot = (v) => d[0] * v[0] + d[1] * v[1] + d[2] * v[2];
        const w = dot(cam.f);
        if (w < 0.004) return null;
        return [
            ((dot(cam.r) / (w * cam.tan * (W / H)) + 1) * W) / 2,
            ((1 - dot(cam.u) / (w * cam.tan)) * H) / 2,
        ];
    }

    /** Whether land stands between the camera and a point. */
    function hidden(p) {
        const [x, y, z] = p, [ex, ey, ez] = cam.eye;
        for (let i = 1; i < 26; i++) {
            const k = i / 26, a = x + (ex - x) * k, b = z + (ez - z) * k;
            if (a < 0 || a > 1 || b < 0 || b > 1) continue;
            if (metres(a, b) * here.rise > y + (ey - y) * k + 0.002) return true;
        }
        return false;
    }

    // ---- the land
    const program = gl.createProgram();
    function shader(type, text) {
        const s = gl.createShader(type);
        gl.shaderSource(s, "#version 300 es\nprecision highp float;\n" + text);
        gl.compileShader(s);
        gl.attachShader(program, s);
    }
    shader(gl.VERTEX_SHADER, `
        in float h; uniform vec3 eye, f, r, u; uniform vec2 lens; out vec2 uv; out float far;
        void main() {
            uv = vec2(gl_VertexID % ${N}, gl_VertexID / ${N}) / ${N - 1}.0;
            vec3 d = vec3(uv.x, h, uv.y) - eye;
            far = length(d);
            float w = dot(d, f);
            gl_Position = vec4(dot(d, r) / lens.x, dot(d, u) / lens.y, w * 1.002 - 0.006, w);
        }`);
    shader(gl.FRAGMENT_SHADER, `
        in vec2 uv; in float far; uniform sampler2D land; out vec4 color;
        void main() {
            vec2 e = min(uv, 1.0 - uv);
            float a = smoothstep(0.0, 0.1, min(e.x, e.y));
            vec3 c = mix(texture(land, uv).rgb, vec3(0.80, 0.87, 0.93), 0.6 * smoothstep(0.35, 2.4, far));
            color = vec4(c * a, a);
        }`);
    gl.linkProgram(program);
    gl.useProgram(program);
    const uniform = (n) => gl.getUniformLocation(program, n);
    const U = { eye: uniform("eye"), f: uniform("f"), r: uniform("r"), u: uniform("u") };
    const LENS = uniform("lens");
    const index = new Uint32Array((N - 1) * (N - 1) * 6);
    for (let j = 0, n = 0; j < N - 1; j++)
        for (let i = 0; i < N - 1; i++, n += 6) {
            const k = j * N + i;
            index.set([k, k + N, k + 1, k + 1, k + N, k + N + 1], n);
        }
    const corners = gl.createBuffer();
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    function upload(land, image) {
        land.shape = gl.createVertexArray();
        gl.bindVertexArray(land.shape);
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, corners);
        gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, index, gl.STATIC_DRAW);
        gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
        gl.bufferData(gl.ARRAY_BUFFER, land.heights.map((m) => m * land.rise), gl.STATIC_DRAW);
        const h = gl.getAttribLocation(program, "h");
        gl.enableVertexAttribArray(h);
        gl.vertexAttribPointer(h, 1, gl.FLOAT, false, 0, 0);
        land.skin = gl.createTexture();
        gl.bindTexture(gl.TEXTURE_2D, land.skin);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, image);
        gl.generateMipmap(gl.TEXTURE_2D);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
        const sharp = gl.getExtension("EXT_texture_filter_anisotropic");
        if (sharp) gl.texParameteri(gl.TEXTURE_2D, sharp.TEXTURE_MAX_ANISOTROPY_EXT, 8);
    }

    function drawLand() {
        gl.viewport(0, 0, land.width, land.height);
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        gl.bindVertexArray(here.shape);
        gl.bindTexture(gl.TEXTURE_2D, here.skin);
        for (const k in U) gl.uniform3fv(U[k], cam[k]);
        gl.uniform2f(LENS, cam.tan * (W / H), cam.tan);
        gl.drawElements(gl.TRIANGLES, index.length, gl.UNSIGNED_INT, 0);
    }

    // ---- the way, the places and the photos
    const ink = lines.getContext("2d");
    const DARK = "rgba(12,18,26,.65)", WARM = "#ffbe6f";

    function stroke(color, width, dash) {
        ink.strokeStyle = color;
        ink.lineWidth = width;
        ink.setLineDash(dash || []);
        ink.stroke();
    }
    function write(s, x, y, size) {
        ink.font = "500 " + size + "px 'JetBrains Mono', monospace";
        ink.textAlign = "center";
        ink.setLineDash([]);
        ink.lineWidth = 3.5;
        ink.strokeStyle = DARK;
        ink.fillStyle = "#fff";
        ink.strokeText(s, x, y);
        ink.fillText(s, x, y);
    }
    function dot(s, size, color, ring, width) {
        ink.beginPath();
        ink.arc(s[0], s[1], size, 0, 7);
        ink.fillStyle = color;
        ink.fill();
        stroke(ring, width);
    }

    function drawWay() {
        const k = lines.width / W;
        ink.setTransform(k, 0, 0, k, 0, 0);
        ink.clearRect(0, 0, W, H);
        ink.lineCap = ink.lineJoin = "round";
        const all = path.map((p, i) => ({ s: project(p), dim: i > here.air && hidden(p) }));
        const me = project(along(cam.p)), { air } = here, { gone } = cam;
        // Only the parts in view, or only those behind the land.
        function trace(from, to, dim) {
            ink.beginPath();
            let pen = false;
            for (let i = Math.ceil(from); i <= to; i++) {
                const { s, dim: d } = all[i];
                const on = s && d === dim;
                if (on && !pen) ink.moveTo(...((i > from && all[i - 1].s) || s));
                if (on) ink.lineTo(...s);
                pen = on;
            }
            if (pen && me && to === cam.p) ink.lineTo(...me);
        }
        trace(gone, path.length - 1, false);
        stroke("rgba(255,255,255,.75)", 1.8, [1, 6]);
        trace(air, gone, true);
        stroke("rgba(255,196,120,.4)", 2, [2, 5]);
        trace(air, gone, false);
        stroke(DARK, 6);
        stroke(WARM, 3);
        trace(0, Math.min(air, gone), false);
        stroke("rgba(255,255,255,.95)", 2.2, [7, 6]);

        const size = W < 560 ? 10.5 : 12;
        for (const [name, x, z] of here.peaks) {
            const p = [x, metres(x, z) * here.rise + 0.003, z], s = project(p);
            if (!s || s[1] < 78 || cam.over > 0.6 || hidden(p)) continue;
            write("▴", s[0], s[1], size);
            write(name, s[0], s[1] - 3 - size, size);
        }
        const open = STOPS.find((s) => time > s.from && time < s.to);
        const round = W < 560 ? 10 : 13, taken = [];
        for (const s of STOPS) {
            if (s.on !== here || s === open || !s.pin) continue;
            const [x, y, z] = path[s.at], q = project([x, y, z]);
            if (!q || all[s.at].dim || taken.some((o) => Math.hypot(o[0] - q[0], o[1] - q[1]) < round * 1.9)) continue;
            taken.push(q);
            ink.save();
            ink.beginPath();
            ink.arc(q[0], q[1], round, 0, 7);
            stroke(DARK, 5);
            stroke("#fff", 3);
            ink.clip();
            ink.drawImage(s.pin, 80, 0, 320, 320, q[0] - round, q[1] - round, round * 2, round * 2);
            ink.restore();
        }
        for (const [name, p] of here.names) {
            const s = all[p].s;
            if (!s || s[1] < 64 || all[p].dim) continue;
            const pinned = taken.some((o) => Math.hypot(o[0] - s[0], o[1] - s[1]) < round * 2);
            if (!pinned) dot(s, 4, p <= gone ? WARM : "#fff", DARK, 1.5);
            if (!open) write(name, s[0], s[1] + (pinned ? round : 4) + 4 + size, size);
        }
        if (me && cam.over < 0.9) dot(me, 6, WARM, "#fff", 2.5);
        showPhoto(open);
    }

    const photo = $("photo"), picture = photo.querySelector("img"), caption = photo.querySelector("figcaption");
    let shown = null;
    function showPhoto(stop) {
        photo.classList.toggle("on", !!stop);
        if (!stop) return;
        if (shown !== stop) {
            shown = stop;
            picture.src = "./journey/" + stop.photo + ".jpg";
            picture.alt = stop.name;
            caption.replaceChildren(stop.name, Object.assign(document.createElement("time"), { textContent: stop.clock }));
            photo.classList.toggle("small", !stop.stay || !!stop.small);
        }
        const s = project(flying(stop.on, stop.at) ? along(cam.p) : path[stop.at]);
        if (!s) return;
        const w = photo.offsetWidth, h = photo.offsetHeight;
        const beside = W > 560;
        const x = clamp(s[0] - (beside ? w + 26 : w / 2), 12, W - w - 12);
        const y = clamp(s[1] - (beside ? h * 0.6 : h + 22), 52, Math.max(52, H - h - 84));
        photo.style.transform = "translate(" + x + "px," + y + "px)";
    }

    // ---- the strip along the bottom: the journey in time, with its heights
    const flying = (land, p) => p < land.air || land === wide;
    function strip() {
        let d = "M0 60";
        for (let i = 0; i <= 250; i++) {
            const s = shot((i / 250) * END);
            const m = flying(s.land, s.p) ? 0 : ROUTE.high[Math.round(s.p) - 60];
            d += "L" + i * 4 + " " + (54 - (m / ROUTE.high.at(-1)) * 44).toFixed(1);
        }
        root.querySelectorAll(".journey-heights > path").forEach((e) => e.setAttribute("d", d + "L1000 60Z"));
        for (const s of STOPS) {
            const mark = document.createElement("i");
            mark.style.left = (s.rest / END) * 100 + "%";
            $("strip").append(mark);
        }
        scrub.max = END;
    }

    const done = root.querySelector("#journey-clip rect");
    function words() {
        const [, day, where] = DAYS.filter((v) => time >= v[0]).pop();
        $("day").textContent = day;
        $("where").textContent = where;
        $("up").textContent = cam.over > 0.9 ? "" : flying(here, cam.p) ? "in the air" : high(cam.p);
        done.setAttribute("width", (time / END) * 1000);
        scrub.value = time;
        scrub.setAttribute("aria-valuetext", day + ", " + where);
        $("head").style.left = (time / END) * 100 + "%";
        const off = Math.min(...CUTS.map((c) => Math.abs(time - c)));
        $("cloud").style.opacity = ease(clamp(1.25 - off / 0.9, 0, 1));
    }

    function frame(now) {
        queued = false;
        if (!seen || !W) return;
        if (playing) {
            if (last) time = Math.min(END, time + Math.min(0.1, (now - last) / 1000) * pace(time));
            last = now;
        }
        aim(time);
        drawLand();
        drawWay();
        words();
        if (playing && time >= END) setPlaying(false);
        if (playing || idle) ask();
    }
    function ask() {
        if (queued) return;
        queued = true;
        requestAnimationFrame(frame);
    }

    function setPlaying(on) {
        playing = on;
        idle = false;
        last = 0;
        root.classList.add("started");
        root.classList.toggle("playing", on);
        btn.setAttribute("aria-label", on ? "Pause" : "Relive the journey");
        ask();
    }
    function play() {
        if (!playing && time >= END) time = 0;
        if (!still) return setPlaying(!playing);
        // For those who asked for less motion: from stop to stop, no flying.
        const next = STOPS.find((s) => s.rest > time + 0.1);
        time = next ? next.rest : END;
        setPlaying(false);
    }
    btn.addEventListener("click", play);
    $("start").addEventListener("click", () => {
        play();
        btn.focus({ preventScroll: true });
    });
    scrub.addEventListener("input", () => {
        time = +scrub.value;
        setPlaying(false);
    });

    async function load(src) {
        const image = new Image();
        image.src = "./journey/" + src;
        await image.decode();
        return image;
    }
    async function build(land) {
        const [h, skin] = await Promise.all(land.files.map(load));
        const c = document.createElement("canvas");
        c.width = c.height = N;
        const g = c.getContext("2d", { willReadFrequently: true });
        g.drawImage(h, 0, 0);
        const px = g.getImageData(0, 0, N, N).data;
        // Heights are kept in steps of two metres, in red and green.
        land.heights = Float32Array.from({ length: N * N }, (_, i) => (px[i * 4] * 256 + px[i * 4 + 1]) * 2);
        enter(land);
        land.path = land.way();
        upload(land, skin);
    }
    Promise.all([build(near), build(wide)]).then(() => {
        strip();
        new ResizeObserver(() => {
            W = land.clientWidth;
            H = land.clientHeight;
            const d = devicePixelRatio || 1;
            for (const [canvas, most] of [[land, 1.5], [lines, 2]]) {
                canvas.width = W * Math.min(d, most);
                canvas.height = H * Math.min(d, most);
            }
            ask();
        }).observe(land);
        new IntersectionObserver(([e]) => {
            seen = e.isIntersecting;
            last = 0;
            if (seen) ask();
        }).observe(root);
        root.classList.add("ready");
        for (const s of STOPS) load(s.photo + ".jpg").then((i) => { s.pin = i; ask(); });
    });
})();
