'use strict';
const { formatBytes, formatDuration } = require('./lib/format');

function describe(file) {
  return `${file.name}: ${formatBytes(file.size)}, ${formatDuration(file.length)}`;
}

if (require.main === module) {
  console.log(describe({ name: 'talk.mp3', size: 3 * 1024 * 1024, length: 3725 }));
}

module.exports = { describe };
