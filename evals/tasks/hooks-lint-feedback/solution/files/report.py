"""Report text."""


def header(title):
    return title.upper()


def footer(company, year, contact_email, phone):
    """The last line of a report."""
    return (
        f"© {year} {company}. Questions? "
        f"Write to {contact_email} or call {phone}."
    )
