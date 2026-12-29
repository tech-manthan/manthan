'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { slugify } = require('../src/slugify');

test('slugify', () => {
  assert.strictEqual(slugify('Hello World'), 'hello-world');
  assert.strictEqual(slugify('a, b & c'), 'a-b-c');
  assert.strictEqual(slugify('--Hi!--'), 'hi');
});
