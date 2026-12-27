// Tests for i18n/format.ts: node --test 'native-ios/scripts/strings/*.test.mjs'
//
// Ported from the React Native app's src/i18n/__tests__/format.test.ts when
// format.ts moved here. Swift's FormatTests port the same cases for Format.swift.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ts = createRequire(path.join(HERE, 'package.json'))('typescript');

function load(file) {
  const { outputText } = ts.transpileModule(fs.readFileSync(file, 'utf8'), {
    fileName: file,
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  });
  const module = { exports: {} };
  new Function('exports', 'module', outputText)(module.exports, module);
  return module.exports;
}

const { ago, longDate, plural, sentenceList } = load(path.join(HERE, 'i18n/format.ts'));

test('plural picks the form by count', () => {
  assert.equal(plural(1, 'item', 'items'), '1 item');
  assert.equal(plural(0, 'item', 'items'), '0 items');
  assert.equal(plural(3, 'item', 'items'), '3 items');
});

test('sentenceList joins like a sentence, without a serial comma', () => {
  assert.equal(sentenceList([]), '');
  assert.equal(sentenceList(['a']), 'a');
  assert.equal(sentenceList(['a', 'b']), 'a and b');
  assert.equal(sentenceList(['a', 'b', 'c']), 'a, b and c');
});

const now = Date.UTC(2026, 9, 2, 12);
const minute = 60_000;
const hour = 60 * minute;
const day = 24 * hour;

for (const [elapsed, expected] of [
  [0, 'just now'],
  [59_000, 'just now'],
  [minute, '1 minute ago'],
  [5 * minute, '5 minutes ago'],
  [hour, '1 hour ago'],
  [3 * hour, '3 hours ago'],
  [day, 'yesterday'],
  [47 * hour, 'yesterday'],
  [2 * day, '2 days ago'],
  [29 * day, '29 days ago'],
  [30 * day, '1 month ago'],
  [64 * day, '2 months ago'],
  [365 * day, '1 year ago'],
  [800 * day, '2 years ago'],
]) {
  test(`ago: ${elapsed} ms ago reads ${expected}`, () => {
    assert.equal(ago(now - elapsed, now), expected);
  });
}

test('ago reads a time from a phone with a fast clock as just now', () => {
  assert.equal(ago(now + 5 * minute, now), 'just now');
});

test('longDate formats en-GB with the month spelled out', () => {
  assert.equal(longDate(Date.UTC(2026, 8, 2, 12)), '2 September 2026');
});
