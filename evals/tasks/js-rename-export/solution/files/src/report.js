'use strict';
const { formatIsoDate } = require('./dates');

/** One line per event: `YYYY-MM-DD name`. */
function eventLines(events) {
  return events.map((e) => `${formatIsoDate(e.at)} ${e.name}`);
}

module.exports = { eventLines };
