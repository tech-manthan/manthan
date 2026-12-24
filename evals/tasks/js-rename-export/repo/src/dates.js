'use strict';

/** `YYYY-MM-DD` of a Date, in UTC. */
function formatDate(date) {
  return date.toISOString().slice(0, 10);
}

module.exports = { formatDate };
