'use strict';
const { getUserName } = require('./users');

function greeting(user) {
  return `Hello, ${getUserName(user)}!`;
}

module.exports = { greeting };
