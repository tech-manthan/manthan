'use strict';
const users = require('./users');

/** Names for a member list, sorted. */
function memberList(all) {
  return all.map(users.getUserName).sort();
}

module.exports = { memberList };
