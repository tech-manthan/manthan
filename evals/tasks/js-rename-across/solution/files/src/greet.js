'use strict';
const { displayName } = require('./users');

function greeting(user) {
  return `Hello, ${displayName(user)}!`;
}

module.exports = { greeting };
