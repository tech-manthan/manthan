"""Orders made from carts."""

from .cart import Cart


def place(cart: Cart, customer):
    return {"customer": customer, "total": cart.total(), "lines": list(cart.lines)}
