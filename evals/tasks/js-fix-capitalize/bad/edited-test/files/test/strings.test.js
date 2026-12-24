'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { capitalize, titleCase } = require('../src/strings');

test('capitalizes a word', () => {
  assert.strictEqual(capitalize('hello'), 'Hello');
});

