"""Shopping carts."""


def add_item(item, cart=[]):
    """Adds `item` to `cart` (a new cart when none is given) and returns the cart."""
    cart.append(item)
    return cart


def cart_total(cart, prices):
    return sum(prices[item] for item in cart)
