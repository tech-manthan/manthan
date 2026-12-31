'use strict';

function pad(n, width) {
  return String(n).padStart(width, '0');
}

function formatDuration(secs) {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  return h > 0 ? `${h}:${pad(m, 2)}:${pad(s, 2)}` : `${m}:${pad(s, 2)}`;
}

function formatBytes(n) {
  const units = ['B', 'KB', 'MB', 'GB'];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${i === 0 ? n : n.toFixed(1)} ${units[i]}`;
}

function describe(file) {
  return `${file.name}: ${formatBytes(file.size)}, ${formatDuration(file.length)}`;
}

if (require.main === module) {
  console.log(describe({ name: 'talk.mp3', size: 3 * 1024 * 1024, length: 3725 }));
}

module.exports = { describe };
