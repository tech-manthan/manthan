'use strict';
const out = [];
for (var i = 0; i < 3; i++) {
  setTimeout(() => {
    out.push(i);
    if (out.length === 3) console.log(out.join(' '));
  }, 0);
}
