'use strict';

function displayName(user) {
  return user.nick || `${user.first} ${user.last}`;
}

module.exports = { displayName };
