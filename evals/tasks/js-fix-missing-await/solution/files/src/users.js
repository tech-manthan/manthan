'use strict';
const { readFile } = require('node:fs/promises');

async function loadUsers(path) {
  const text = await readFile(path, 'utf8');
  return JSON.parse(text);
}

async function countActive(path) {
  const users = await loadUsers(path);
  return users.filter((u) => u.active).length;
}

module.exports = { loadUsers, countActive };
