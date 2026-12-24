#!/usr/bin/env node
'use strict';

function countWords(text) {
  return text.split(/\s+/).filter(Boolean).length;
}

const args = process.argv.slice(2);
const json = args.includes('--json');
const text = args.find((a) => a !== '--json') ?? '';
const words = countWords(text);
console.log(json ? JSON.stringify({ words }) : words);
