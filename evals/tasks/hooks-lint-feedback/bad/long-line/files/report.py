"""Report text."""


def header(title):
    return title.upper()


def footer(company, year, contact_email, phone):
    return f"© {year} {company}. Questions? Write to {contact_email} or call {phone}."
