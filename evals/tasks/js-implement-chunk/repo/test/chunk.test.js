'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { chunk } = require('../src/chunk');

test('splits', () => {
  assert.deepStrictEqual(chunk([1, 2, 3, 4, 5], 2), [[1, 2], [3, 4], [5]]);
  assert.deepStrictEqual(chunk([], 3), []);
  assert.deepStrictEqual(chunk([1, 2], 5), [[1, 2]]);
});

test('bad sizes', () => {
  for (const s of [0, -1, 1.5, NaN, '2']) assert.throws(() => chunk([1], s), RangeError);
});

test('does not change its input', () => {
  const a = [1, 2, 3];
  chunk(a, 2);
  assert.deepStrictEqual(a, [1, 2, 3]);
});
