'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { pad, formatDuration, formatBytes } = require('../lib/format');
const { describe } = require('..');

test('format helpers', () => {
  assert.strictEqual(pad(5, 3), '005');
  assert.strictEqual(formatDuration(65), '1:05');
  assert.strictEqual(formatDuration(3725), '1:02:05');
  assert.strictEqual(formatBytes(512), '512 B');
  assert.strictEqual(formatBytes(1536), '1.5 KB');
});

test('describe', () => {
  assert.strictEqual(describe({ name: 'a', size: 2048, length: 59 }), 'a: 2.0 KB, 0:59');
});
