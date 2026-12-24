The bug is `items.slice(start, start + size - 1)`. The end index of `slice` is exclusive: it
already stops before `start + size`, so subtracting 1 drops the last item of every page. It
should be `items.slice(start, start + size)`.
