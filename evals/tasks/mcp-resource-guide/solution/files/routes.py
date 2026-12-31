ROUTES = []


def list_customers():
    return []


def list_invoices(customer_id):
    return []


ROUTES.append(("GET", "/api/v2/customers", list_customers))
ROUTES.append(("GET", "/api/v2/customers/{customer_id}/invoices", list_invoices))
