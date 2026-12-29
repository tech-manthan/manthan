'use strict';
const { loadTitles } = require('./store');

loadTitles(process.argv[2], (err, titles) => {
  if (err) {
    console.error(`error: ${err.message}`);
    process.exitCode = 1;
    return;
  }
  console.log(titles.join('\n'));
});
