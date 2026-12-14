#!/usr/bin/env node
// Turns the server's OpenAPI document (`thuis openapi`) into the one the iPhone client is generated
// from: native-ios/openapi/thuis.json (docs/thuis/api-client.md).
//
//   node native-ios/scripts/openapi/prepare.mjs <raw.json> [--out native-ios/openapi/thuis.json]
//   node native-ios/scripts/openapi/prepare.mjs <raw.json> --check   # exit 1 if thuis.json is stale
//
// What it changes, and nothing else:
//   - drops the operations the app never calls: every operation the server marks with
//     `x-thuis-audience` (browser, agent, console, probe: the sign-in and invite pages, the print
//     agent's and thuis-backup's routes, the console's own tools, health probes; see the backend's
//     CONVENTIONS.md). Everything else is generated;
//   - drops the component schemas no kept operation reaches any more;
//   - adds the schemas the server refers to without publishing them (MISSING_SCHEMAS);
//   - rewrites a nullable reference, `"x": {"oneOf": [{"$ref": ...}, {"type": "null"}]}` with `x`
//     required, as `"x": {"$ref": ...}` with `x` not required. swift-openapi-generator 1.14 skips
//     the `null` branch and then the whole property (ReturnsCase.shop, InventoryContainerDetail.qr
//     would be missing); an optional property decodes `null` and an absent key alike, and in a
//     request body it is left out when nil, which the server reads as "not given".
// The output is written with sorted object keys and two-space indentation, so a server change
// shows as a small, readable diff.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const NATIVE = path.resolve(HERE, '..', '..');
const DEFAULT_OUT = path.join(NATIVE, 'openapi', 'thuis.json');

/**
 * Operation ids to drop although the server does not mark them with `x-thuis-audience` (none
 * today: the server marks every operation the apps must not call).
 */
export const DROPPED = {};

/**
 * Schemas the server's document refers to but does not publish (utoipa leaves out an enum that
 * only a query parameter uses). Each is added only while the server's document lacks it, from
 * the Rust type named in `source`; once the server publishes it, the entry is unused and this
 * script says so, and it should be removed. Backend request: docs/thuis/README.md, "Requests to
 * the backend".
 */
export const MISSING_SCHEMAS = {};

const METHODS = ['get', 'put', 'post', 'delete', 'patch', 'head', 'options', 'trace'];

function sortKeys(value) {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, sortKeys(value[key])]),
    );
  }
  return value;
}

/** `{oneOf: [A, {type: 'null'}]}` (either order) → A, else null. */
function nullableBranch(schema) {
  if (!schema || typeof schema !== 'object' || !Array.isArray(schema.oneOf) || schema.oneOf.length !== 2) return null;
  const isNull = (s) => s && typeof s === 'object' && s.type === 'null' && Object.keys(s).length === 1;
  const [a, b] = schema.oneOf;
  if (isNull(b) && !isNull(a)) return a;
  if (isNull(a) && !isNull(b)) return b;
  return null;
}

/** Rewrites every nullable reference property in the document (see the header). Returns the count. */
function unwrapNullableProperties(value) {
  let count = 0;
  if (Array.isArray(value)) {
    for (const item of value) count += unwrapNullableProperties(item);
    return count;
  }
  if (!value || typeof value !== 'object') return 0;
  if (value.properties && typeof value.properties === 'object') {
    for (const [name, property] of Object.entries(value.properties)) {
      const branch = nullableBranch(property);
      if (!branch) continue;
      const { oneOf: _dropped, ...rest } = property;
      value.properties[name] = { ...rest, ...branch };
      if (Array.isArray(value.required)) value.required = value.required.filter((r) => r !== name);
      count += 1;
    }
  }
  for (const child of Object.values(value)) count += unwrapNullableProperties(child);
  return count;
}

function collectRefs(value, into) {
  if (Array.isArray(value)) {
    for (const item of value) collectRefs(item, into);
  } else if (value && typeof value === 'object') {
    for (const [key, child] of Object.entries(value)) {
      if (key === '$ref' && typeof child === 'string') into.add(child);
      else collectRefs(child, into);
    }
  }
}

export function prepare(raw) {
  const doc = structuredClone(raw);
  const seen = new Set();
  for (const [route, item] of Object.entries(doc.paths ?? {})) {
    for (const method of METHODS) {
      const operation = item[method];
      if (!operation) continue;
      const id = operation.operationId;
      if (!id) throw new Error(`${method.toUpperCase()} ${route} has no operationId`);
      seen.add(id);
      if (operation['x-thuis-audience'] || id in DROPPED) delete item[method];
    }
    if (!METHODS.some((method) => item[method])) delete doc.paths[route];
  }
  const unknown = Object.keys(DROPPED).filter((id) => !seen.has(id));
  if (unknown.length) {
    // A dropped operation the server no longer has: the list is out of date. Say so rather than
    // silently keeping a stale entry.
    console.error(`prepare.mjs: note: not in the document any more: ${unknown.join(', ')}`);
  }

  // Fill in the schemas the server refers to without publishing them, then stop on any other
  // dangling reference: the generator cannot resolve one, and guessing a type would hide it.
  const schemas = doc.components?.schemas ?? {};
  const prefix = '#/components/schemas/';
  const everyRef = new Set();
  collectRefs(doc, everyRef);
  for (const [name, { source, schema }] of Object.entries(MISSING_SCHEMAS)) {
    if (name in schemas) {
      console.error(`prepare.mjs: note: the server now publishes ${name}; remove it from MISSING_SCHEMAS`);
    } else if (everyRef.has(prefix + name)) {
      console.error(`prepare.mjs: warning: the server refers to ${name} without publishing it; added from ${source}`);
      schemas[name] = schema;
    }
  }
  const dangling = [...everyRef].filter((ref) => ref.startsWith(prefix) && !(ref.slice(prefix.length) in schemas));
  if (dangling.length) {
    throw new Error(`references to schemas the document does not define: ${dangling.join(', ')}`);
  }

  const unwrapped = unwrapNullableProperties(doc);
  const leftover = JSON.stringify(doc).includes('"type":"null"}');
  if (leftover) console.error('prepare.mjs: warning: a `null` schema is left that is not a nullable property');
  if (process.env.PREPARE_VERBOSE) console.error(`prepare.mjs: ${unwrapped} nullable references made optional`);

  // Keep only the schemas the kept operations reach (transitively), plus Problem.
  const keep = new Set(['Problem']);
  const pending = new Set();
  collectRefs(doc.paths, pending);
  while (pending.size) {
    const [ref] = pending;
    pending.delete(ref);
    if (!ref.startsWith(prefix)) continue;
    const name = ref.slice(prefix.length);
    if (keep.has(name) || !(name in schemas)) continue;
    keep.add(name);
    collectRefs(schemas[name], pending);
  }
  for (const name of Object.keys(schemas)) if (!keep.has(name)) delete schemas[name];
  return sortKeys(doc);
}

function main() {
  const args = process.argv.slice(2);
  const input = args.find((arg) => !arg.startsWith('--'));
  if (!input) {
    console.error('usage: prepare.mjs <raw openapi.json> [--out <file>] [--check]');
    process.exit(2);
  }
  const outAt = args.indexOf('--out');
  const out = outAt >= 0 ? path.resolve(args[outAt + 1]) : DEFAULT_OUT;
  const prepared = `${JSON.stringify(prepare(JSON.parse(fs.readFileSync(input, 'utf8'))), null, 2)}\n`;
  if (args.includes('--check')) {
    const current = fs.existsSync(out) ? fs.readFileSync(out, 'utf8') : '';
    if (current !== prepared) {
      console.error(`prepare.mjs: ${path.relative(process.cwd(), out)} is stale; run scripts/openapi/generate.sh`);
      process.exit(1);
    }
    console.log('prepare.mjs: thuis.json is current');
    return;
  }
  fs.writeFileSync(out, prepared);
  const parsed = JSON.parse(prepared);
  const operations = Object.values(parsed.paths).flatMap((item) => METHODS.filter((m) => item[m]));
  console.log(
    `prepare.mjs: wrote ${path.relative(process.cwd(), out)}: ${operations.length} operations, ` +
      `${Object.keys(parsed.components.schemas).length} schemas`,
  );
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
