#!/usr/bin/env node
// Lists the `reason` values the Thuis server puts on its refusals and splits them by the area that
// writes their text (docs/thuis/README.md, "Strings"). Reads the backend's sources, never changes
// them:
//
//   node native-ios/scripts/openapi/reasons.mjs [--backend <dir>]           print them per area
//   node native-ios/scripts/openapi/reasons.mjs [--backend <dir>] --write   write each area's Fixtures/reasons.txt
//   node native-ios/scripts/openapi/reasons.mjs [--backend <dir>] --check   exit 1 if a fixture differs
//
// --backend defaults to the main checkout's backend/ (read-only use). Each area's test compares
// its provider's reason set with its reasons.txt, so a reason the server gained fails that test
// until the area writes its text.
//
// How a reason is recognised: a string literal `"<module>.<word>"` (one dot) in
// modules/{returns,inventory,recognize}/src, minus the literals that are not reasons (NOT_REASONS:
// permissions, entities, notification kinds, jobs, audit actions), plus every
// `.reason("<area>.<word>")` in crates/ (the kernel's printing reasons). Comment lines are not
// read: a doc comment's example (`.reason("returns.already_refunded")` in the kernel's error.rs)
// is not a reason the server sends. A new literal that is not a reason shows up as a new reason:
// add it to NOT_REASONS with a word on what it is.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const NATIVE = path.resolve(HERE, '..', '..');
const KIT_TESTS = path.join(NATIVE, 'Packages', 'InventoryKit', 'Tests');
const DEFAULT_BACKEND = '/home/walid/inventory-app/backend';

/** Module literals that are not reasons. */
export const NOT_REASONS = new Set([
  // permissions
  'returns.read', 'returns.write', 'returns.print', 'inventory.read', 'inventory.write',
  // entity kinds (events, links, audit)
  'returns.case', 'returns.label', 'returns.template',
  'inventory.container', 'inventory.item', 'inventory.photo', 'inventory.place',
  'inventory.qr_binding', 'inventory.tag',
  // jobs and audit actions
  'inventory.prune_departures', 'inventory.prune_request_keys', 'inventory.imported',
]);

/** The area that writes the text for a reason. */
export function areaOf(reason) {
  if (reason.startsWith('inventory.') || reason.startsWith('recognize.')) return 'inventory';
  if (/^returns\.(file_[a-z_]+|upload_interrupted|too_many_pages|page_too_large|no_such_page|frame_invalid|preview_size|render_[a-z_]+)$/.test(reason)) {
    return 'labelEditor';
  }
  if (reason.startsWith('returns.') || reason.startsWith('printing.')) return 'returns';
  return 'core';
}

const FIXTURE = {
  inventory: path.join(KIT_TESTS, 'FeatureInventoryTests', 'Fixtures', 'reasons.txt'),
  returns: path.join(KIT_TESTS, 'FeatureReturnsTests', 'Fixtures', 'reasons.txt'),
  labelEditor: path.join(KIT_TESTS, 'LabelEditorTests', 'Fixtures', 'reasons.txt'),
  core: path.join(KIT_TESTS, 'AppCoreTests', 'Fixtures', 'reasons.txt'),
};

/** A Rust file without its comment lines (`//`, `///`, `//!`), so examples in docs are not read. */
function rustCode(file) {
  return fs.readFileSync(file, 'utf8').split('\n').filter((line) => !line.trimStart().startsWith('//')).join('\n');
}

function rustFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...rustFiles(full));
    else if (entry.name.endsWith('.rs')) out.push(full);
  }
  return out;
}

export function collect(backend) {
  const reasons = new Set();
  for (const module of ['returns', 'inventory', 'recognize']) {
    const pattern = new RegExp(`"(${module}\\.[a-z_]+)"`, 'g');
    for (const file of rustFiles(path.join(backend, 'modules', module, 'src'))) {
      for (const match of rustCode(file).matchAll(pattern)) {
        if (!NOT_REASONS.has(match[1])) reasons.add(match[1]);
      }
    }
  }
  for (const file of rustFiles(path.join(backend, 'crates'))) {
    for (const match of rustCode(file).matchAll(/\.reason\("([a-z_]+\.[a-z_]+)"\)/g)) {
      reasons.add(match[1]);
    }
  }
  const byArea = { core: [], inventory: [], returns: [], labelEditor: [] };
  for (const reason of [...reasons].sort()) byArea[areaOf(reason)].push(reason);
  return byArea;
}

function readFixture(file) {
  if (!fs.existsSync(file)) return null;
  return fs.readFileSync(file, 'utf8').split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
}

function main() {
  const args = process.argv.slice(2);
  const at = args.indexOf('--backend');
  const backend = path.resolve(at >= 0 ? args[at + 1] : DEFAULT_BACKEND);
  const byArea = collect(backend);
  if (args.includes('--write')) {
    for (const [area, list] of Object.entries(byArea)) {
      if (area === 'core' && list.length === 0) continue;
      const header = `# Reasons the server sends that the ${area} area writes texts for.\n# Made by native-ios/scripts/openapi/reasons.mjs from the backend sources; do not edit by hand.\n`;
      fs.mkdirSync(path.dirname(FIXTURE[area]), { recursive: true });
      fs.writeFileSync(FIXTURE[area], header + list.map((r) => `${r}\n`).join(''));
      console.log(`reasons.mjs: ${path.relative(process.cwd(), FIXTURE[area])}: ${list.length}`);
    }
    return;
  }
  if (args.includes('--check')) {
    let stale = false;
    for (const [area, list] of Object.entries(byArea)) {
      const current = readFixture(FIXTURE[area]) ?? [];
      const added = list.filter((r) => !current.includes(r));
      const gone = current.filter((r) => !list.includes(r));
      if (added.length || gone.length) {
        stale = true;
        console.error(`reasons.mjs: ${area}: new ${added.join(', ') || '-'}; gone ${gone.join(', ') || '-'}`);
      }
    }
    if (stale) process.exit(1);
    console.log('reasons.mjs: every reasons.txt is current');
    return;
  }
  for (const [area, list] of Object.entries(byArea)) console.log(`${area} (${list.length}): ${list.join(' ')}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
