"""Invoices."""

import logging

log = logging.getLogger("billing")


def pay(invoice):
    invoice["paid"] = True
    log.info("[billing] invoice %s paid", invoice["id"])
    return invoice
