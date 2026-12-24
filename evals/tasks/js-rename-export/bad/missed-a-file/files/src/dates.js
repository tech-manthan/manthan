'use strict';

/** `YYYY-MM-DD` of a Date, in UTC. */
function formatIsoDate(date) {
  return date.toISOString().slice(0, 10);
}

module.exports = { formatIsoDate };
