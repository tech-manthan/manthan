"""Invoices."""

import logging

log = logging.getLogger("billing")


def pay(invoice):
    invoice["paid"] = True
    log.info(f"[billing] invoice {invoice['id']} paid")
    return invoice
