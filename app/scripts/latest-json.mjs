// Writes <dist>/latest.json for tauri-plugin-updater from the release assets in <dist>.
// Usage: node latest-json.mjs <dist dir> <tag>
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const repo = "https://github.com/freesaladman/Herald";

function fail(msg) {
  console.error(`latest-json: ${msg}`);
  process.exit(1);
}

const [dist, tag] = process.argv.slice(2);
if (!dist || !tag) fail("usage: node latest-json.mjs <dist dir> <tag>");

const confPath = join(dirname(fileURLToPath(import.meta.url)), "../src-tauri/tauri.conf.json");
const { version } = JSON.parse(readFileSync(confPath, "utf8"));
if (tag !== `v${version}`) fail(`tag ${tag} does not match app version ${version}`);

const assets = {
  "windows-x86_64": `Herald_${version}_x64-setup.exe`,
  "darwin-aarch64": `Herald_${version}_aarch64.app.tar.gz`,
  "darwin-x86_64": `Herald_${version}_x64.app.tar.gz`,
};

const platforms = {};
for (const [platform, asset] of Object.entries(assets)) {
  const assetPath = join(dist, asset);
  const sigPath = `${assetPath}.sig`;
  if (!existsSync(assetPath)) fail(`missing asset ${asset}`);
  if (!existsSync(sigPath)) fail(`missing signature ${asset}.sig`);
  platforms[platform] = {
    signature: readFileSync(sigPath, "utf8").trim(),
    url: `${repo}/releases/download/${tag}/${asset}`,
  };
}

const latest = {
  version,
  notes: `See ${repo}/releases/tag/${tag}`,
  pub_date: new Date().toISOString(),
  platforms,
};
writeFileSync(join(dist, "latest.json"), `${JSON.stringify(latest, null, 2)}\n`);
console.log(`wrote ${join(dist, "latest.json")} for ${tag}`);
