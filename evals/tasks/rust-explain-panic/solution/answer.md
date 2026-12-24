`last_word` indexes the vector with `words[words.len()]`. Indexes run from 0 to `len() - 1`, so
`words.len()` is one past the end and the index is out of bounds, which panics. It should be
`words[words.len() - 1]` (or `words.last()`).
