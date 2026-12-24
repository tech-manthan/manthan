`add_item` uses a mutable default argument, `cart=[]`. The default list is created once, when the
function is defined, and the same list is reused by every call that does not pass a cart, so
items from one "new" cart appear in the next. Use `cart=None` and create a new list inside.
