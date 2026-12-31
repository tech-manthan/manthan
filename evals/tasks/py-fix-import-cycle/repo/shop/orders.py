from shop.customers import customer_name


def order_label(order):
    return f"#{order['id']} for {customer_name(order['customer'])}"


def open_orders(orders):
    return [o for o in orders if not o.get("closed")]
