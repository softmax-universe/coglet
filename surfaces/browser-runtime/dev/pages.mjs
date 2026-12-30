// Makes the pages that share something with Softmax's home page, for build.sh.
import { readFileSync, writeFileSync } from "node:fs";

const root = new URL("../", import.meta.url);
const read = (name) => readFileSync(new URL(`pages/${name}.html`, root), "utf8");
const write = (name, text) => writeFileSync(new URL(`build/web/${name}.html`, root), text);

const home = read("home");
const withBear = (bear) => home.replace(/<\/body>(?![\s\S]*<\/body>)/, () => `${bear}</body>`);
// For everybody who tries Babybear, and with Softmax Connect's one script.
write("test", withBear('<coglet-babybear floating hidden cogent="cogent"></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>'));
write("home", withBear('<script src="/runtime/js/connect.js" async></script>'));
// Cogora shows `cogent` at the plain address of its public host. The home page has the
// fonts and the logo, so that they are in the repository once.
const license = /<!-- Fonts inside this page:[\s\S]*?-->/.exec(home)[0];
const fonts = home.match(/@font-face\{[^}]*?url\("data:[^}]*\}/g).join("\n");
const [, logo] = /<img src="(data:image\/png;base64,[^"]+)"/.exec(home);
write("cogent", read("playground").replace("<!--FONTS-->", () => `${license}\n<style>${fonts}</style>`).replaceAll('"LOGO"', () => `"${logo}"`));
