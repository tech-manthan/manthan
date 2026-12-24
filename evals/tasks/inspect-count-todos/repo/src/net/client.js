// TODO: retry on network errors
function get(url) {
  return fetch(url); // TODO: add a timeout
}
module.exports = { get };
