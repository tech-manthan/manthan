ROUTES = []


def list_customers():
    return []


def list_invoices(customer_id):
    return []


ROUTES.append(("GET", "/api/v2/customers", list_customers))
