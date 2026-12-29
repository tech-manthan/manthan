'use strict';
const fs = require('node:fs/promises');

/** Reads a JSON file of notes and returns the titles, sorted. */
async function loadTitles(path) {
  const text = await fs.readFile(path, 'utf8');
  const notes = JSON.parse(text);
  return notes.map((n) => n.title).sort();
}

module.exports = { loadTitles };
