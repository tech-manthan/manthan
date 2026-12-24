'use strict';

/** Page `page` (from 0) of `items`, `size` items per page. */
function paginate(items, page, size) {
  const start = page * size;
  return items.slice(start, start + size - 1);
}

/** Number of pages. */
function pageCount(items, size) {
  return Math.ceil(items.length / size);
}

module.exports = { paginate, pageCount };
