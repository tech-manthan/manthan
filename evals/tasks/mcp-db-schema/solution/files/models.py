"""CRM models."""

from dataclasses import dataclass


@dataclass
class Customer:
    id: int
    email: str
    full_name: str
    is_active: bool
    balance: float
