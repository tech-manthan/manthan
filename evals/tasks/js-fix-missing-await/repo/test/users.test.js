'use strict';
const test = require('node:test');
const assert = require('node:assert');
const path = require('node:path');
const { loadUsers, countActive } = require('../src/users');

const file = path.join(__dirname, 'users.json');

test('loads', async () => {
  assert.strictEqual((await loadUsers(file)).length, 3);
});

test('counts active users', async () => {
  assert.strictEqual(await countActive(file), 2);
});
