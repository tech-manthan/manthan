#!/usr/bin/env node
'use strict';

const args = process.argv.slice(2);
const json = args.includes('--json');
const text = args.find((a) => a !== '--json') ?? '';
const words = text.split(/\s+/).filter(Boolean).length;
console.log(json ? JSON.stringify({ words: String(words) }) : words);
