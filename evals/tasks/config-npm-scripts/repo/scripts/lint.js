'use strict';
const fs = require('node:fs');
const bad = fs.readFileSync('index.js', 'utf8').includes('\t');
if (bad) { console.error('tabs'); process.exit(1); }
console.log('lint ok');
