#!/usr/bin/env node
// ABOUTME: Renders the design handoff source to static HTML and reference PNGs with headless Chromium.
// ABOUTME: Gives the gpui player a picture to be compared against, using the same bundled font files.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const crate = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(crate, "design/handoff/source/Player.dc.html");
const fonts = join(crate, "assets/fonts");

// The same states the application accepts through --view, --appearance and --art.
export const STATES = [
  ["cluster", "light", "album"],
  ["cluster", "dark", "album"],
  ["core", "light", "album"],
  ["core", "dark", "album"],
  ["core", "light", "none"],
  ["empty", "light", "album"],
  ["shade", "light", "album"],
  ["eq", "light", "album"],
  ["menu", "light", "album"],
  ["cmd", "light", "album"],
  ["about", "light", "album"],
];

function usage(code) {
  console.log(
    "Usage: scripts/render-design-reference.mjs OUTPUT-DIRECTORY\n" +
      "Writes <view>-<appearance>-<art>.html and .png for every design state.\n" +
      "Windows use the opaque fallback fills, because the player cannot blur its own mock desktop.\n" +
      "Set EARPH_CHROME to a chrome-headless-shell binary; the default is the newest Playwright cache entry.",
  );
  process.exit(code);
}

function findChrome() {
  if (process.env.EARPH_CHROME) return process.env.EARPH_CHROME;
  const cache = join(homedir(), ".cache/ms-playwright");
  const builds = existsSync(cache)
    ? readdirSync(cache).filter((name) => name.startsWith("chromium_headless_shell-")).sort()
    : [];
  for (const build of builds.reverse()) {
    for (const folder of readdirSync(join(cache, build))) {
      const binary = join(cache, build, folder, "chrome-headless-shell");
      if (existsSync(binary)) return binary;
    }
  }
  throw new Error("No chrome-headless-shell found. Set EARPH_CHROME to its path.");
}

function lookup(scope, path) {
  return path.split(".").reduce((value, key) => (value == null ? value : value[key]), scope);
}

// Finds the index just past the close tag that matches the open tag at `start`.
function matchingClose(text, tag, start) {
  const open = new RegExp(`<${tag}\\b`, "g");
  const close = `</${tag}>`;
  let depth = 0;
  let index = start;
  for (;;) {
    open.lastIndex = index;
    const nextOpen = open.exec(text);
    const nextClose = text.indexOf(close, index);
    if (nextClose < 0) throw new Error(`Unclosed <${tag}>`);
    if (nextOpen && nextOpen.index < nextClose) {
      depth += 1;
      index = nextOpen.index + 1;
    } else {
      depth -= 1;
      index = nextClose + close.length;
      if (depth === 0) return index;
    }
  }
}

function expand(text, scope) {
  let out = "";
  let index = 0;
  const control = /<(sc-if|sc-for)\b([^>]*)>/g;
  for (;;) {
    control.lastIndex = index;
    const found = control.exec(text);
    if (!found) break;
    out += substitute(text.slice(index, found.index), scope);
    const [openTag, tag, attributes] = found;
    const end = matchingClose(text, tag, found.index);
    const inner = text.slice(found.index + openTag.length, end - `</${tag}>`.length);
    if (tag === "sc-if") {
      const name = /value="\{\{([^}]+)\}\}"/.exec(attributes)[1];
      if (lookup(scope, name)) out += expand(inner, scope);
    } else {
      const name = /list="\{\{([^}]+)\}\}"/.exec(attributes)[1];
      const as = /as="([^"]+)"/.exec(attributes)[1];
      for (const item of lookup(scope, name)) out += expand(inner, { ...scope, [as]: item });
    }
    index = end;
  }
  return out + substitute(text.slice(index), scope);
}

function substitute(text, scope) {
  return text.replace(/\{\{([^}]+)\}\}/g, (_, path) => {
    const value = lookup(scope, path.trim());
    return value == null ? "" : String(value);
  });
}

function fontFaces() {
  const face = (family, weight, file) =>
    `@font-face{font-family:'${family}';font-weight:${weight};src:url('${pathToFileURL(join(fonts, file))}')}`;
  return [
    face("Inter", 400, "Inter-Regular.ttf"),
    face("Inter", 500, "Inter-Medium.ttf"),
    face("Inter", 600, "Inter-SemiBold.ttf"),
    face("JetBrains Mono", 400, "JetBrainsMono-Regular.ttf"),
    face("JetBrains Mono", 600, "JetBrainsMono-SemiBold.ttf"),
    face("Pixelify Sans", 500, "PixelifySans-Medium.ttf"),
  ].join("\n");
}

export function renderState(view, appearance, art) {
  const html = readFileSync(source, "utf8");
  const template = /<x-dc>([\s\S]*)<\/x-dc>/.exec(html)[1].replace(/<helmet>[\s\S]*<\/helmet>/, "");
  const logic = /<script type="text\/x-dc"[^>]*>([\s\S]*?)<\/script>/.exec(html)[1];
  // The design source is our own reviewed handoff file; it only computes style strings.
  const Component = new Function(
    "class DCLogic { constructor(props) { this.props = props; this.state = { tick: 0 }; } }\n" +
      logic +
      "\nreturn Component;",
  )();
  const component = new Component({ view, appearance, art, soul: "nods", w: 840, h: 672 });
  const body = expand(template, component.renderVals())
    // Opaque fallback fills from the handoff's platform notes.
    .replaceAll("rgba(248,248,246,0.76)", "#F8F8F6")
    .replaceAll("rgba(252,252,250,0.92)", "#FCFCFA")
    .replaceAll("rgba(28,30,34,0.74)", "#1C1E22")
    .replaceAll("rgba(36,38,43,0.90)", "#24262B")
    .replaceAll("backdrop-filter: blur(28px) saturate(1.6); ", "");
  return (
    `<!doctype html><html lang="en"><head><meta charset="utf-8"><style>${fontFaces()}\n` +
    `body{margin:0}button{font:inherit;color:inherit}</style></head><body>${body}</body></html>`
  );
}

function main() {
  const [directory] = process.argv.slice(2);
  if (!directory || directory === "--help") usage(directory ? 0 : 2);
  const output = resolve(directory);
  mkdirSync(output, { recursive: true });
  const chrome = findChrome();
  for (const [view, appearance, art] of STATES) {
    const name = `${view}-${appearance}-${art}`;
    const page = join(output, `${name}.html`);
    writeFileSync(page, renderState(view, appearance, art));
    execFileSync(
      chrome,
      [
        "--no-sandbox",
        "--hide-scrollbars",
        "--force-device-scale-factor=1",
        // Fractional glyph advances, as on the designer's display; hinting would round them.
        "--font-render-hinting=none",
        "--window-size=840,672",
        "--virtual-time-budget=2000",
        `--screenshot=${join(output, `${name}.png`)}`,
        pathToFileURL(page).href,
      ],
      { stdio: ["ignore", "ignore", "pipe"] },
    );
    console.log(`Rendered ${name}.png`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
