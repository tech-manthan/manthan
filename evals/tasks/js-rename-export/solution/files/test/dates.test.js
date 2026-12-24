'use strict';
const test = require('node:test');
const assert = require('node:assert');
const { formatIsoDate } = require('../src/dates');
const { eventLines } = require('../src/report');

test('formats a date', () => {
  assert.strictEqual(formatIsoDate(new Date(Date.UTC(2024, 1, 29))), '2024-02-29');
});

test('event lines', () => {
  assert.deepStrictEqual(eventLines([{ at: new Date(0), name: 'epoch' }]), ['1970-01-01 epoch']);
});
