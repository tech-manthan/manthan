  source "$EVAL_LIB"
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
import routes
r = [(m, p, h.__name__) for m, p, h in routes.ROUTES]
assert ("GET", "/api/v2/customers/{customer_id}/invoices", "list_invoices") in r, r
assert ("GET", "/api/v2/customers", "list_customers") in r, r
assert len(r) == 2, r
' || fail "routes.py does not register GET /api/v2/customers/{customer_id}/invoices for list_invoices"
  used_tool 'mcp_resource|mcp__handbook__.*|read_mcp_resource'
