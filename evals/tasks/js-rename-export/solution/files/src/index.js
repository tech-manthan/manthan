'use strict';
const dates = require('./dates');
const { eventLines } = require('./report');

console.log(dates.formatIsoDate(new Date(0)));
console.log(eventLines([{ at: new Date(0), name: 'epoch' }]).join('\n'));
