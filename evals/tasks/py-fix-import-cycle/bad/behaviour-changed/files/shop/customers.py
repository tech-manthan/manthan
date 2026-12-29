def customer_name(c):
    return c["name"]


def busy(customer, orders):
    return len([o for o in orders if o["customer"] is customer and not o.get("closed")]) > 2
