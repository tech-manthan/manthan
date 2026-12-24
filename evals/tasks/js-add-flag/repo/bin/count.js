#!/usr/bin/env node
'use strict';

function countWords(text) {
  return text.split(/\s+/).filter(Boolean).length;
}

const text = process.argv[2] ?? '';
console.log(countWords(text));
