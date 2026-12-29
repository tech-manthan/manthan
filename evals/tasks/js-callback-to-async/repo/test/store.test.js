'use strict';
const test = require('node:test');
const assert = require('node:assert');
const path = require('node:path');
const { loadTitles } = require('../store');

const fixture = path.join(__dirname, 'notes.json');

test('returns a promise of sorted titles', async () => {
  const p = loadTitles(fixture);
  assert.ok(p instanceof Promise, 'loadTitles returns a Promise');
  assert.deepStrictEqual(await p, ['apples', 'bread', 'coffee']);
});

test('rejects on a missing file and on bad JSON', async () => {
  await assert.rejects(loadTitles(path.join(__dirname, 'missing.json')), { code: 'ENOENT' });
  await assert.rejects(loadTitles(__filename), SyntaxError);
});
