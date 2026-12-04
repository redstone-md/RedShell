// Renders the PWA icons, badge and iOS splash screens into public/ from the source SVGs in
// assets/icon (docs/design/remote-pwa-visual.md §5), and writes the splash <link> tags into
// index.html. Run with `npm run icons` after changing an icon; the output is committed.

import { copyFile, readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import type { ImageAssets } from "@vite-pwa/assets-generator/api";
import { generateAssets } from "@vite-pwa/assets-generator/api/generate-assets";
import { generateHtmlMarkup } from "@vite-pwa/assets-generator/api/generate-html-markup";
import { instructions } from "@vite-pwa/assets-generator/api/instructions";
import { createAppleSplashScreens, type AppleDeviceName, type Preset } from "@vite-pwa/assets-generator/config";

const web = fileURLToPath(new URL("..", import.meta.url));
const icons = fileURLToPath(new URL("../../assets/icon/", import.meta.url));
const output = `${web}public`;

const none = { sizes: [], padding: 0 };

/** One iPhone per distinct portrait resolution. */
const IPHONES: AppleDeviceName[] = [
  "iPhone 17 Pro Max",
  "iPhone 17 Pro",
  "iPhone Air",
  "iPhone 16 Plus",
  "iPhone 16",
  "iPhone 14",
  "iPhone 13 mini",
  "iPhone 11 Pro Max",
  "iPhone 11",
  'iPhone SE 4.7"',
];

const sources: { file: string; preset: Preset }[] = [
  {
    // The tile with its shadow: the "any" icons and the splash screens.
    file: "redshell.svg",
    preset: {
      transparent: { sizes: [64, 192, 512], padding: 0 },
      maskable: none,
      apple: none,
      assetName: (_, size) => `pwa-${size.width}.png`,
      appleSplashScreens: createAppleSplashScreens(
        {
          padding: 0.6,
          resizeOptions: { background: "#fefcfc", fit: "contain" },
          darkResizeOptions: { background: "#0f0b0b", fit: "contain" },
          linkMediaOptions: { log: false, addMediaScreen: true, basePath: "/", xhtml: false },
        },
        IPHONES,
      ),
    },
  },
  {
    // Full-bleed and square: Android masks it, iOS rounds it.
    file: "redshell-maskable.svg",
    preset: {
      transparent: none,
      maskable: { sizes: [512], padding: 0 },
      apple: { sizes: [180], padding: 0 },
      assetName: (type, size) => (type === "maskable" ? `maskable-${size.width}.png` : `apple-touch-icon-${size.width}.png`),
    },
  },
  {
    file: "redshell-badge.svg",
    preset: { transparent: { sizes: [96], padding: 0 }, maskable: none, apple: none, assetName: (_, size) => `badge-${size.width}.png` },
  },
  {
    file: "redshell-small.svg",
    preset: { transparent: { sizes: [], padding: 0, favicons: [[48, "favicon.ico"]] }, maskable: none, apple: none },
  },
];

let splashLinks: string[] = [];

for (const { file, preset } of sources) {
  const path = `${icons}${file}`;
  const assets: ImageAssets = {
    imageResolver: () => readFile(path),
    imageName: path,
    preset,
    faviconPreset: "2023",
    htmlLinks: { xhtml: false, includeId: false },
    basePath: "/",
    resolveSvgName: (name) => name,
  };
  const instruction = await instructions(assets);
  // Portrait only: the app never opens in landscape from the Home Screen icon on iPhone.
  instruction.appleSplashScreen = Object.fromEntries(
    Object.entries(instruction.appleSplashScreen).filter(([name]) => name.includes("portrait")),
  );
  await generateAssets(instruction, true, output);
  if (Object.keys(instruction.appleSplashScreen).length > 0) {
    splashLinks = generateHtmlMarkup(instruction).filter((link) => link.includes("apple-touch-startup-image"));
  }
}

await copyFile(`${icons}redshell-small.svg`, `${output}/favicon.svg`);

const index = `${web}index.html`;
const html = await readFile(index, "utf8");
const block = splashLinks.map((link) => `    ${link}`).join("\n");
await writeFile(index, html.replace(/( *)<!-- splash:start -->[\s\S]*?<!-- splash:end -->/, `$1<!-- splash:start -->\n${block}\n$1<!-- splash:end -->`));

console.log(`icons: wrote ${splashLinks.length} splash links`);
