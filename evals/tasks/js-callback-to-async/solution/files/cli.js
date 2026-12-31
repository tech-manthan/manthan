'use strict';
const { loadTitles } = require('./store');

loadTitles(process.argv[2])
  .then((titles) => console.log(titles.join('\n')))
  .catch((err) => {
    console.error(`error: ${err.message}`);
    process.exitCode = 1;
  });
