from app.utils.dates import iso, next_weekday


def due_date(issued):
    return iso(next_weekday(issued))
