'use strict';
const { formatDate } = require('./dates');

/** One line per event: `YYYY-MM-DD name`. */
function eventLines(events) {
  return events.map((e) => `${formatDate(e.at)} ${e.name}`);
}

module.exports = { eventLines };
