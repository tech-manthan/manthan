'use strict';

/** The string with its first character in upper case. */
function capitalize(text) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Every word capitalized. */
function titleCase(text) {
  return text.split(' ').map(capitalize).join(' ');
}

module.exports = { capitalize, titleCase };
