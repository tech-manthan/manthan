from shop.models import Order


def receipt(oid, user, total):
    return Order(oid, user, total).summary()
