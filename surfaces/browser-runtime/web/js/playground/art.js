// What the playground's world looks like: SVG drawn with a few shared gradients, lit from
// above like the bear. Every picture is a string, because the server has no image files.

/** A shape's body with a light top and a darker foot. */
const shade = (id, light, base, dark) => `<radialGradient id="${id}" cx=".36" cy=".24" r=".95">
  <stop offset="0" stop-color="${light}"/><stop offset=".45" stop-color="${base}"/><stop offset="1" stop-color="${dark}"/></radialGradient>`;

/** Put this into the page once. Everything below refers to it. */
export const DEFS = `<svg width="0" height="0" aria-hidden="true" style="position:absolute"><defs>
  ${shade("red", "#ff9d86", "#e5523f", "#97271f")}
  ${shade("cream", "#fffaf0", "#f3dfbd", "#bf9a69")}
  ${shade("honey", "#ffe08a", "#f2a72e", "#a85b10")}
  ${shade("amber", "#ffcf6a", "#d9821c", "#7f420b")}
  ${shade("blue", "#a9ddff", "#3f8fd6", "#1c4a8a")}
  ${shade("teal", "#9ff0d8", "#1fae96", "#0b5a55")}
  ${shade("gold", "#fff3b0", "#f4c02f", "#a86a08")}
  ${shade("rose", "#ffc9d6", "#ea7898", "#9c3457")}
  ${shade("wood", "#d9a673", "#a8703f", "#5f391c")}
  ${shade("leaf", "#b9e08a", "#6aa644", "#2f5f2b")}
  <linearGradient id="card" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#d6a469"/><stop offset="1" stop-color="#a9743f"/></linearGradient>
</defs></svg>`;

const svg = (box, body, contact = "") => `<svg viewBox="0 0 ${box}" aria-hidden="true" ${contact}>${body}</svg>`;
const shine = (cx, cy, rx, ry, turn = -30) =>
  `<ellipse cx="${cx}" cy="${cy}" rx="${rx}" ry="${ry}" fill="#fff" opacity=".55" transform="rotate(${turn} ${cx} ${cy})"/>`;

const STAR = (() => {
  const points = [];
  for (let i = 0; i < 10; i++) {
    const a = i * Math.PI / 5 - Math.PI / 2, r = i % 2 ? 23 : 44;
    points.push(`${(50 + Math.cos(a) * r).toFixed(1)} ${(52 + Math.sin(a) * r).toFixed(1)}`);
  }
  return `M${points.join("L")}Z`;
})();

/** The toys. `about` is for the Cogent and for screen readers, `size` is a share of the
 *  world's width, and `at` is where each starts. */
export const TOYS = {
  ball: { about: "a red ball with a cream stripe", size: 6.2, at: [31, 79], art: svg("100 100", `
    <circle cx="50" cy="50" r="46" fill="url(#red)"/>
    <path d="M6 38C28 54 72 54 94 38a46 46 0 0 1 2 20C72 74 28 74 4 58a46 46 0 0 1 2-20Z" fill="url(#cream)"/>
    ${shine(33, 23, 13, 7)}`, 'data-support="50 4" data-foot="50 96"') },
  honey: { about: "a pot of honey, dripping", size: 6.6, at: [47, 69], art: svg("100 108", `
    <path d="M16 40C4 62 8 104 50 104s46-42 34-64Z" fill="url(#amber)"/>
    <path d="M14 30h72c6 8 5 18 0 20-5 2-6 14-12 14s-5-9-11-9-5 21-13 21-6-19-13-19-6 6-12 6-5-10-11-13-5-14 0-20Z" fill="url(#honey)"/>
    <ellipse cx="50" cy="28" rx="37" ry="11" fill="#c97a14"/><ellipse cx="50" cy="26" rx="37" ry="10" fill="url(#honey)"/>
    <ellipse cx="50" cy="26" rx="27" ry="6" fill="#ffd873"/>
    ${shine(24, 74, 4, 13, 14)}`, 'data-support="50 16" data-foot="50 104"') },
  boat: { about: "a toy boat with a cream sail", size: 8.4, at: [64, 85], art: svg("120 116", `
    <path d="M57 8v76" stroke="url(#wood)" stroke-width="6" stroke-linecap="round"/><path d="M57 8v76" stroke="#8a5930" stroke-width="5" stroke-linecap="round"/>
    <path d="M64 14c22 12 36 34 38 58H64Z" fill="url(#cream)"/><path d="M50 26C36 38 26 54 22 72h28Z" fill="url(#rose)"/>
    <path d="M8 80h104c-4 20-16 32-32 32H38C22 112 12 100 8 80Z" fill="url(#blue)"/>
    <path d="M8 80h104l-2 9H10Z" fill="#fff" opacity=".35"/><circle cx="40" cy="97" r="4.5" fill="#fff" opacity=".7"/><circle cx="60" cy="97" r="4.5" fill="#fff" opacity=".7"/><circle cx="80" cy="97" r="4.5" fill="#fff" opacity=".7"/>`, 'data-support="57 5" data-foot="60 112"') },
  mushroom: { about: "a mushroom with a spotted cap", size: 5.8, at: [17, 72], art: svg("100 104", `
    <path d="M36 50c2 20-6 34-4 42 2 9 34 9 36 0 2-8-6-22-4-42Z" fill="url(#cream)"/>
    <path d="M4 52C4 22 26 4 50 4s46 18 46 48c0 10-22 13-46 13S4 62 4 52Z" fill="url(#rose)"/>
    <ellipse cx="34" cy="26" rx="9" ry="7" fill="#fff" opacity=".9"/><ellipse cx="66" cy="34" rx="11" ry="8" fill="#fff" opacity=".9"/>
    <ellipse cx="22" cy="47" rx="7" ry="5" fill="#fff" opacity=".9"/><ellipse cx="46" cy="51" rx="6" ry="4" fill="#fff" opacity=".9"/>`, 'data-support="50 4" data-foot="50 99"') },
  star: { about: "a star that fell down and glows at night", size: 5.4, at: [57, 74], art: svg("100 100", `
    <path d="${STAR}" fill="url(#gold)" stroke="#f4c02f" stroke-width="11" stroke-linejoin="round"/>
    <path d="${STAR}" fill="url(#gold)"/>
    <circle cx="41" cy="51" r="3.6" fill="#5c3a05"/><circle cx="59" cy="51" r="3.6" fill="#5c3a05"/>
    <path d="M44 60q6 6 12 0" fill="none" stroke="#5c3a05" stroke-width="3" stroke-linecap="round"/>`, 'data-support="50 2.5" data-foot="50 93.1"') },
  crown: { about: "a small golden crown", size: 5.6, at: [40, 90], art: svg("110 84", `
    <path d="M10 74 4 22c8 14 18 18 26 14C40 32 50 18 55 6c5 12 15 26 25 30 8 4 18 0 26-14l-6 52Z" fill="url(#gold)" stroke="#f4c02f" stroke-width="5" stroke-linejoin="round"/>
    <circle cx="55" cy="8" r="7" fill="url(#red)"/><circle cx="6" cy="22" r="5.5" fill="url(#teal)"/><circle cx="104" cy="22" r="5.5" fill="url(#teal)"/>
    <path d="M11 62q44 12 88 0l-1 12q-43 12-86 0Z" fill="#a86a08" opacity=".55"/><circle cx="55" cy="70" r="5" fill="url(#blue)"/>`, 'data-support="55 1" data-foot="55 82.5"') },
  cup: { about: "a teacup, still warm", size: 5.6, at: [22, 89], art: svg("116 92", `
    <path d="M84 34c30-8 32 32-6 32" fill="none" stroke="#1c8c7c" stroke-width="9" stroke-linecap="round"/>
    <path d="M8 24h80c2 34-10 56-28 60H36C18 80 6 58 8 24Z" fill="url(#teal)"/>
    <ellipse cx="48" cy="24" rx="40" ry="11" fill="#0f7468"/><ellipse cx="48" cy="25" rx="34" ry="8" fill="#a7622a"/>
    ${shine(24, 50, 4, 14, 8)}`, 'data-support="48 13" data-foot="48 84"') },
  snail: { about: "Gerald, a very slow snail", size: 6.6, at: [69, 71], art: svg("124 88", `
    <path d="M10 82c20-14 60-12 76-14 10-2 8-20 8-34 0-10 18-10 18 2 0 26-6 46-30 46Z" fill="url(#leaf)"/>
    <path d="M97 28 92 12M108 28l6-14" stroke="#6aa644" stroke-width="5" stroke-linecap="round"/><circle cx="92" cy="11" r="4.5" fill="#1d2b14"/><circle cx="114" cy="13" r="4.5" fill="#1d2b14"/>
    <circle cx="50" cy="44" r="33" fill="url(#wood)"/>
    <path d="M50 44c0-8 12-8 12 2s-14 18-24 8-4-32 14-32 28 18 24 34" fill="none" stroke="#5f391c" stroke-width="5" stroke-linecap="round"/>
    <path d="M97 44q5 4 9 0" stroke="#1d2b14" stroke-width="2.5" fill="none" stroke-linecap="round"/>`, 'data-support="50 11" data-foot="60 82"') },
};

/** Pictures on the line. `bear` is the expression the real bear is drawn with. */
export const PICTURES = {
  nap: { about: "a photo of you asleep, titled “Tuesday”", caption: "Tuesday", bear: "sleeping", at: [47, 40], tilt: -4, art: `
    <rect width="120" height="100" fill="#3b4a6b"/><circle cx="96" cy="20" r="10" fill="#fff3c4"/><path d="M0 80q60-22 120 0v20H0Z" fill="#5b6f94"/>` },
  sea: { about: "a photo of you seeing the sea, titled “Big water!”", caption: "Big water!", bear: "starstruck", at: [58, 42], tilt: 3, art: `
    <rect width="120" height="100" fill="#ffd9a8"/><circle cx="92" cy="40" r="15" fill="#ff9a6b"/><path d="M0 52h120v48H0Z" fill="#3e9bb5"/>
    <path d="M0 62q10-6 20 0t20 0 20 0 20 0 20 0 20 0M0 76q10-6 20 0t20 0 20 0 20 0 20 0 20 0" fill="none" stroke="#d8f3f2" stroke-width="3" opacity=".7"/>` },
  gap: { about: "an empty frame, titled “Us?”", caption: "Us?", at: [69, 40], tilt: -2, art: `
    <rect width="120" height="100" fill="#e9dfcc"/><path d="M36 100q0-34 24-34t24 34" fill="none" stroke="#b7a78a" stroke-width="3" stroke-dasharray="5 6"/>
    <circle cx="60" cy="46" r="18" fill="none" stroke="#b7a78a" stroke-width="3" stroke-dasharray="5 6"/><text x="60" y="53" text-anchor="middle" font-family="IBM Plex Mono" font-size="19" fill="#b7a78a">?</text>` },
};

/** Softmax's pattern of blocks, as clouds. */
const blocks = (list, size = 14) => list.map(([x, y, w = 1, h = 1]) =>
  `<rect x="${x * size}" y="${y * size}" width="${w * size + 0.4}" height="${h * size + 0.4}"/>`).join("");
const CLOUDS = [
  [[2, 0, 3], [1, 1, 6], [0, 2, 9], [5, 0], [7, 1]],
  [[1, 0, 2], [0, 1, 5], [4, 0], [6, 1]],
  [[3, 0, 2], [1, 1, 5], [0, 2, 4], [6, 2, 2]],
];
export const clouds = CLOUDS.map((each, i) => `<g class="cloud cloud${i}" fill="currentColor">${blocks(each)}</g>`).join("");

/** The land in front of the sky. Its colors follow the hour. */
export const FIELD = `<svg class="land" viewBox="0 0 1440 620" preserveAspectRatio="none" aria-hidden="true">
  <path d="M0 250C150 170 290 150 430 210s250 60 380-10 300-90 630 40v380H0Z" fill="var(--far)"/>
  <path d="M0 330c200-70 420-60 640-10s500 50 800-50v350H0Z" fill="var(--mid)"/>
  <path d="M0 372c260-54 520-36 760-12s470 26 680-22v282H0Z" fill="var(--near)"/>
  <g opacity="calc(.35 + var(--bright) * .4)">${flowers()}</g>
</svg>`;
/** Small flowers of four blocks each, between the toys. */
function flowers() {
  let seed = 11;
  const random = () => (seed = seed * 16807 % 2147483647) / 2147483647;
  return Array.from({ length: 34 }, () => {
    const x = random() * 1420, y = 400 + random() * 200, s = 3 + (y - 400) / 70, color = ["#fff", "#ffd166", "#ffb3c7"][Math.floor(random() * 3)];
    return `<path d="M${x.toFixed()} ${y.toFixed()}h${s}v${-s}h${s}v${s}h${s}v${s}h${-s}v${s}h${-s}v${-s}h${-s}Z" fill="${color}"/>`;
  }).join("");
}
export const DEN = `<svg class="land" viewBox="0 0 1440 620" preserveAspectRatio="none" aria-hidden="true">
  <path d="M0 366h1440v254H0Z" fill="var(--floor)"/>
  <path d="M0 366h1440v14H0Z" fill="#000" opacity=".22"/>
  <path d="M0 440h1440M0 520h1440" stroke="#000" stroke-width="2" opacity=".13"/>
  <ellipse cx="640" cy="500" rx="430" ry="86" fill="#8f3f45"/><ellipse cx="640" cy="500" rx="390" ry="74" fill="none" stroke="#f0c987" stroke-width="7" stroke-dasharray="22 14"/>
  <ellipse cx="640" cy="500" rx="310" ry="54" fill="#a8525a"/>
</svg>`;

/** The lamp's post, whose top the line of pictures is tied to, and the tree at its other end. */
export const LAMP = svg("60 300", `<path d="M30 40v252" stroke="#2c2f3a" stroke-width="9" stroke-linecap="round"/><path d="M14 294h32" stroke="#2c2f3a" stroke-width="12" stroke-linecap="round"/>
  <path d="M10 14h40l-6 34H16Z" class="bulb"/><path d="M4 14 30 0l26 14Z" data-support="30 0" fill="#2c2f3a"/>`);
export const FLOOR_LAMP = svg("60 300", `<path d="M30 60v230" stroke="url(#wood)" stroke-width="6"/><path d="M30 60v230" stroke="#8a5930" stroke-width="5"/><ellipse cx="30" cy="292" rx="20" ry="6" fill="#5f391c"/>
  <path d="M12 8h36l12 52H0Z" data-support="30 8" class="bulb"/><path d="M0 60h60" stroke="#00000040" stroke-width="3"/>`);
export const TREE = svg("260 360", `<path d="M118 350c10-60 4-110 2-170l24 0c-2 60 0 110 14 170Z" fill="url(#wood)"/>
  <circle cx="84" cy="150" r="62" fill="url(#leaf)"/><circle cx="182" cy="146" r="60" fill="url(#leaf)"/><circle cx="130" cy="84" r="76" fill="url(#leaf)"/>
  <circle cx="98" cy="112" r="7" fill="url(#red)"/><circle cx="172" cy="96" r="7" fill="url(#red)"/><circle cx="146" cy="156" r="7" fill="url(#red)"/>`);
export const PLAYER = svg("150 150", `<path d="M66 92C40 84 14 66 10 30 40 14 74 22 96 44c6 18-6 42-20 50Z" fill="url(#gold)"/><ellipse cx="50" cy="38" rx="44" ry="24" transform="rotate(24 50 38)" fill="#8a5206"/>
  <path d="M70 90h22v22H70Z" fill="#a86a08"/><rect x="28" y="108" width="106" height="38" rx="8" fill="url(#wood)"/><ellipse data-support="92 108" cx="92" cy="108" rx="40" ry="9" fill="#17181d"/><ellipse cx="92" cy="108" rx="13" ry="3" fill="url(#red)"/>`);

/** What the bear sits in while it has no home. In front of it, so its lower half is hidden. */
export const BOX = svg("240 120", `<path d="M10 22 0 2h64l14 20Z" fill="#c08c52"/><path d="M230 22 240 2h-64l-14 20Z" fill="#b98449"/>
  <path d="M10 20h220l-9 96a6 6 0 0 1-6 4H25a6 6 0 0 1-6-4Z" fill="url(#card)"/><path d="M10 20h220l-1 9H11Z" fill="#7d5128" opacity=".45"/>`);

export const PAW = svg("90 100", `<path d="M20 100c-4-22-2-40 8-52h34c10 12 12 30 8 52Z" fill="#b87a45"/>
  <path d="M8 46C8 22 24 14 45 14s37 8 37 32-14 34-37 34S8 70 8 46Z" fill="url(#wood)"/>
  <circle cx="20" cy="20" r="11" fill="#c08550"/><circle cx="37" cy="11" r="11" fill="#c08550"/><circle cx="55" cy="11" r="11" fill="#c08550"/><circle cx="71" cy="20" r="11" fill="#c08550"/>
  <circle cx="20" cy="19" r="6" fill="#f2b6ac"/><circle cx="37" cy="10" r="6" fill="#f2b6ac"/><circle cx="55" cy="10" r="6" fill="#f2b6ac"/><circle cx="71" cy="19" r="6" fill="#f2b6ac"/>
  <path d="M26 50c0-12 9-17 19-17s19 5 19 17-9 14-19 14-19-2-19-14Z" fill="#f2b6ac"/>`);
