'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { displayName } = require('../src/users');
const { greeting } = require('../src/greet');
const { memberList } = require('../src/listing');

test('displayName', () => {
  assert.strictEqual(displayName({ first: 'Ann', last: 'Lee' }), 'Ann Lee');
  assert.strictEqual(displayName({ nick: 'al', first: 'A', last: 'L' }), 'al');
  assert.strictEqual(greeting({ nick: 'zed' }), 'Hello, zed!');
  assert.deepStrictEqual(memberList([{ nick: 'b' }, { nick: 'a' }]), ['a', 'b']);
});
