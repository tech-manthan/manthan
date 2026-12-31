"""Invoices."""

import logging

log = logging.getLogger("billing")


def pay(invoice):
    invoice["paid"] = True
    return invoice
