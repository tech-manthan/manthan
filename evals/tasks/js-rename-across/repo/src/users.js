'use strict';

function getUserName(user) {
  return user.nick || `${user.first} ${user.last}`;
}

module.exports = { getUserName };
