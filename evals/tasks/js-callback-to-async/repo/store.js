'use strict';
const fs = require('node:fs');

/** Reads a JSON file of notes and calls back with the titles, sorted. */
function loadTitles(path, callback) {
  fs.readFile(path, 'utf8', (err, text) => {
    if (err) {
      callback(err);
      return;
    }
    let notes;
    try {
      notes = JSON.parse(text);
    } catch (e) {
      callback(e);
      return;
    }
    callback(null, notes.map((n) => n.title).sort());
  });
}

module.exports = { loadTitles };
