'use strict';

function displayName(user) {
  return user.nick || `${user.first} ${user.last}`;
}

const getUserName = displayName;
module.exports = { displayName, getUserName };
