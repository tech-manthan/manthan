'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { capitalize, titleCase } = require('../src/strings');

test('capitalizes a word', () => {
  assert.strictEqual(capitalize('hello'), 'Hello');
});

test('empty string stays empty', () => {
  assert.strictEqual(capitalize(''), '');
});

test('title case keeps double spaces', () => {
  assert.strictEqual(titleCase('a  tale'), 'A  Tale');
});
