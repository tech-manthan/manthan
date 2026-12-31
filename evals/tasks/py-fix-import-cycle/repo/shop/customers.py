from shop.orders import open_orders


def customer_name(c):
    return c["name"].title()


def busy(customer, orders):
    return len(open_orders([o for o in orders if o["customer"] is customer])) > 2
